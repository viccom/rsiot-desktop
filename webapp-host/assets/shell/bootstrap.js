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
(function () {
  'use strict';
  var invoke = window.__TAURI__.core.invoke;
  var $ = function (id) { return document.getElementById(id); };
  var MAX_REPAIRS = 3;
  var entered = false;
  var generation = 0;
  var repairs = 0;

  function showError(m) { $('error').textContent = String(m); $('error').hidden = false; }
  function clearError() { $('error').hidden = true; $('error').textContent = ''; }
  function setStep(m) { if (m) $('step').textContent = m; }
  // 终止在飞的轮询（代际 +1）并把页面切成「可手动重试」。
  function stopForRetry() {
    generation += 1;
    $('bar').hidden = true;
    $('retry').hidden = false;
    $('retry').onclick = startServices;
  }
  function fail(message) {
    showError(message || '启动失败');
    stopForRetry();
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
    return invoke('enter_shell');
  }

  function pollOnce(gen) {
    if (entered || gen !== generation) return;
    Promise.all([invoke('task_state_cmd'), invoke('services_status')]).then(function (res) {
      if (entered || gen !== generation) return;
      var task = res[0] || {};
      var missing = missingServices(res[1]);
      if (task.message) setStep(task.message);
      if (task.running) return tickLater(gen, 600);
      if (task.outcome === 'failed') return fail(task.message);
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
      var labels = (snap && snap.shell && snap.shell.labels) || {};
      if (snap && snap.title) { $('title').textContent = snap.title; document.title = snap.title; }
      $('retry').textContent = labels.start || '启动服务';
      // auto_start：无条件走 start（幂等附着 + 补起缺失 + 完成播种），全绿后再进外壳。
      if (snap && snap.auto_start) return startServices();
      // 不自启：只有后端本来就全绿才放行，否则停在引导页等用户点按钮。
      return invoke('services_status').then(function (items) {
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
