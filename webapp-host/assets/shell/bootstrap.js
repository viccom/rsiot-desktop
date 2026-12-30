// 冷启动引导页（Tauri 内嵌，tauri.localhost）：宿主尚在启动时，窗口不能直接指向
// http://127.0.0.1:21010/__shell——那正是要由壳来启动的服务本身（鸡生蛋死锁 → Windows
// 实测「127.0.0.1 拒绝连接」）。本页经 Tauri invoke 拉起服务并显示进度，**整条必需服务链
// 就绪且编排任务成功收尾**后，才由 Rust `enter_shell` 把顶层窗口导航到宿主同源外壳页
//（此后 cookie/SSE 同源）。
//
// 就绪判定 = 「全部 required 且未 skipped 的服务健康」，**不是只看宿主**（2026-12-29 实测修正）。
// 旧实现只要 host 健康就进外壳，而外壳页带 ?booted=1 又跳过 auto_start：外壳「停止全部」刻意
// 保留 webapp-host（否则界面失联），于是重开 exe 时「host 健康 / rs-iot、simulator 已死」的
// 半存活态会被直接放行进页面 —— 页面能开、/api/* 全 502，且再没有一方去补起缺失服务
//（用户所见「有时后台进程并未都启动」的直接成因）。
// 现在每次都调 start：内核幂等，健康的直接附着、缺的补起；演示工程播种也在 start 内完成，
// 因此进入外壳时九屏工程必然已就位。播种失败经 [app] seed_required 让任务以失败收尾 →
// 停在引导页显示原因，而不是放行进空工程。
//
// 展示层（2026-12-30）：服务清单逐项点亮（starting/ready/failed）、真百分比进度条、
// 最近一条日志行。**状态机未动**——start/轮询/代际/有界重试语义与 2026-12-29 修正版一致。
(function () {
  'use strict';
  var invoke = window.__TAURI__.core.invoke;
  var $ = function (id) { return document.getElementById(id); };
  var MAX_REPAIRS = 3;
  var entered = false;
  var generation = 0;
  var repairs = 0;
  // 服务清单是否已建（首次拿到 services_status 后按 id 建 DOM 行，之后原地更新状态）
  var listBuilt = false;

  function showError(m) { $('error').textContent = String(m); $('error').hidden = false; }
  function clearError() { $('error').hidden = true; $('error').textContent = ''; }
  function setStep(m) { if (m) $('step').textContent = m; }

  // ---- 展示层：服务清单 / 真进度 / 日志行 ----
  function requiredList(items) {
    return (items || []).filter(function (s) { return !s.skipped && s.required !== false; });
  }
  function buildList(items) {
    if (listBuilt) return;
    var req = requiredList(items);
    if (!req.length) return;
    var ol = $('services');
    ol.innerHTML = '';
    req.forEach(function (s) {
      var li = document.createElement('li');
      li.dataset.sid = s.id;
      li.title = s.name || s.id;
      var dot = document.createElement('span'); dot.className = 'dot';
      var name = document.createElement('span'); name.className = 'name';
      name.textContent = s.name || s.id;
      var tail = document.createElement('span'); tail.className = 'tail';
      li.appendChild(dot); li.appendChild(name); li.appendChild(tail);
      ol.appendChild(li);
    });
    listBuilt = true;
  }
  // 状态映射：healthy → ready；alive 未健康 → starting；未 alive → pending；曾失败 → failed。
  // 只标记 required 服务；可选服务不出现在清单里（与就绪门槛一致）。
  function updateList(items, failedNames) {
    var req = requiredList(items);
    var ready = 0;
    req.forEach(function (s) {
      var li = document.querySelector('#services li[data-sid="' + cssEscape(s.id) + '"]');
      if (!li) return;
      var state = s.healthy ? 'ready'
        : s.alive ? 'starting'
        : 'pending';
      if (failedNames && failedNames.indexOf(s.name || s.id) >= 0) state = 'failed';
      if (li.dataset.state !== state) li.dataset.state = state;
      var tail = li.querySelector('.tail');
      if (tail) {
        var line = (s.log_tail || []).filter(Boolean).pop() || '';
        if (line && line !== tail.dataset.v) { tail.textContent = line; tail.dataset.v = line; tail.title = line; }
      }
      if (s.healthy) ready += 1;
    });
    // 真百分比：清单建好后按「就绪/总数」静止显示（不再滑动——滑动只用于清单未建的首拍前）
    if (listBuilt && req.length) {
      var pct = Math.round((ready / req.length) * 100);
      var bar = $('bar');
      bar.classList.remove('indeterminate');
      bar.firstElementChild.style.width = Math.max(pct, 6) + '%';
    }
  }
  function cssEscape(v) {
    return (window.CSS && CSS.escape) ? CSS.escape(v) : v.replace(/["\\]/g, '\\$&');
  }

  // 终止在飞的轮询（代际 +1）并把页面切成「可手动重试」。
  function stopForRetry(failedNames) {
    generation += 1;
    $('bar').hidden = true;
    $('retry').hidden = false;
    $('retry').onclick = startServices;
    // 失败的服务在清单上标红（用户先看到是哪一环断了，再看错误详情）
    if (failedNames && failedNames.length) updateList(lastItems || [], failedNames);
  }
  var lastItems = null;
  function fail(message) {
    showError(message || '启动失败');
    // 从任务消息里粗提服务名标红（如「补齐未就绪的服务：X、Y」）；尽力而为，不影响状态机
    var m = /服务[：:]?\s*(.+)$/.exec(message || '');
    stopForRetry(m ? m[1].split(/[、,，]\s*/) : null);
  }
  function tickLater(gen, delay) {
    setTimeout(function () { if (!entered && gen === generation) pollOnce(gen); }, delay);
  }

  // 未就绪的必需服务名。可选程序（required === false，D14）不随 start 拉起，
  // 把它们算进门槛会让引导页永久等待。
  function missingServices(items) {
    var missing = [];
    (items || []).forEach(function (s) {
      if (s.skipped || s.required === false) return;
      if (!(s.alive && s.healthy)) missing.push(s.name || s.id);
    });
    return missing;
  }

  function enterShell() {
    if (entered) return Promise.resolve();
    entered = true;
    generation += 1;
    setStep('就绪，正在进入…');
    var bar = $('bar');
    bar.classList.remove('indeterminate');
    bar.firstElementChild.style.width = '100%';
    return invoke('enter_shell');
  }

  function pollOnce(gen) {
    if (entered || gen !== generation) return;
    Promise.all([invoke('task_state_cmd'), invoke('services_status')]).then(function (res) {
      if (entered || gen !== generation) return;
      var task = res[0] || {};
      var items = res[1];
      lastItems = items;
      buildList(items);            // 首拍建清单
      updateList(items, null);     // 逐项点亮 + 真进度 + 日志行
      if (task.message) setStep(task.message);
      if (task.running) return tickLater(gen, 600);
      if (task.outcome === 'failed') return fail(task.message);
      var missing = missingServices(items);
      if (missing.length === 0) return enterShell();
      // 任务还没跑出结果（例如编排刚被别的进程接走）→ 继续等，别急着重发 start。
      if (task.outcome !== 'ok') return tickLater(gen, 600);
      // 任务成功收尾却仍有必需服务不健康（例如刚崩在健康检查之后）→ 有界重试再编排一次。
      if (repairs >= MAX_REPAIRS) {
        return fail('后台服务未能全部就绪：' + missing.join('、') + '（可点「重试」）');
      }
      repairs += 1;
      setStep('补齐未就绪的服务：' + missing.join('、'));
      return invoke('start', { ids: null }).catch(function (e) {
        if (String(e).indexOf('已有任务') < 0) return fail(e);
      }).then(function () { tickLater(gen, 600); });
    }).catch(function () {
      // 服务状态查询瞬时报错（服务尚未落盘等）→ 继续等
      tickLater(gen, 800);
    });
  }

  function startServices() {
    clearError();
    repairs = 0;
    $('bar').hidden = false;
    $('bar').classList.add('indeterminate');
    $('retry').hidden = true;
    setStep('正在启动后台服务…');
    var gen = ++generation;
    // 等 invoke 落地再开始轮询：`start` 命令在返回前已把任务置为 running，
    // 先轮询会读到「上一轮任务已结束」的旧状态，白烧一次重试额度。
    invoke('start', { ids: null }).then(function () {
      if (!entered && gen === generation) pollOnce(gen);
    }).catch(function (e) {
      // 已有任务在跑（例如重复点击 / 单实例聚焦）→ 照样轮询那个任务
      if (String(e).indexOf('已有任务') < 0) return fail(e);
      if (!entered && gen === generation) pollOnce(gen);
    });
  }

  function boot() {
    invoke('snapshot').then(function (snap) {
      var shell = (snap && snap.shell) || {};
      var labels = shell.labels || {};
      // 品牌化（[shell.splash]）：主色/背景由配置透传（零额外请求）；非法/缺省值回落到内置主题
      if (shell.splash_accent) {
        try { document.documentElement.style.setProperty('--accent', String(shell.splash_accent)); } catch (e) { /* 忽略非法值 */ }
      }
      if (shell.splash_background) {
        try { document.body.style.background = String(shell.splash_background); } catch (e) { /* 忽略非法值 */ }
      }
      if (snap && snap.title) { $('title').textContent = snap.title; document.title = snap.title; }
      $('retry').textContent = labels.start || '启动服务';
      // 图标：零 Rust 方案——适配包把图标放包内 shell/（载荷），boot 页与外壳同源相对路径直取；
      // 加载失败（无图标/老包）onerror 隐藏，布局不塌。
      var img = $('logo');
      img.onerror = function () { img.hidden = true; };
      img.onload = function () { img.hidden = false; };
      img.src = 'icon.ico';
      // auto_start：无条件走 start（幂等附着 + 补起缺失 + 完成播种），全绿后再进外壳。
      if (snap && snap.auto_start) return startServices();
      // 不自启：只有后端本来就全绿才放行，否则停在引导页等用户点按钮。
      return invoke('services_status').then(function (items) {
        lastItems = items;
        buildList(items);
        updateList(items, null);
        var missing = missingServices(items);
        if (missing.length === 0) return enterShell();
        setStep('后台服务未启动：' + missing.join('、'));
        $('bar').hidden = true;
        $('retry').hidden = false;
        $('retry').onclick = startServices;
      });
    }).catch(function (e) {
      showError(e);
      $('retry').hidden = false;
      $('retry').onclick = startServices;
    });
  }

  boot();
})();
