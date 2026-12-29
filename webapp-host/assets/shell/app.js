// 宿主同源外壳页：顶栏切换 Web 入口（单 iframe）+ 后台服务抽屉 + 首启凭据。
// 与 HMI/管理台内容**同源**（都由本宿主 127.0.0.1:21010 提供）——顶层直载本页 +
// iframe 同源 → SameSite=Lax 会话 cookie 正常发送，SSE 不再 401（消除 Tauri 双 origin 跨站）。
// 进程控制经宿主 `/__ctl/*`（webapp-host 转 rsiot-desktop-core，与 rsiotctl 同源）。
// 宿主是**常驻控制台**（方案 2）：服务列表不显示它、「停止全部」不停它；关窗才全停。
// 关窗行为由 console.toml 的 close_behavior 决定（tray = 最小化到托盘 / stop = 全停退出 / keep = 壳退服务留），
// 面板「完全退出」在任何一档都 = 停止全部 + 关闭桌面程序（经宿主落标记、壳消费，不走 Tauri IPC）。
(function () {
  'use strict';
  var $ = function (id) { return document.getElementById(id); };
  var snapshot = null, status = [], timer = null, autoStarted = false, autoOpened = false, lastReady = false, currentEntryId = null;

  function api(path, opts) {
    return fetch('/__ctl' + path, Object.assign({ headers: { 'content-type': 'application/json' } }, opts || {}))
      .then(function (r) { if (!r.ok) return r.text().then(function (t) { throw new Error(t || ('HTTP ' + r.status)); }); return r.json(); });
  }
  function showError(m) { var b = $('error'); b.textContent = m; b.hidden = false; }
  function clearError() { var b = $('error'); b.hidden = true; b.textContent = ''; }
  function fmtElapsed(s) { return s ? Math.max(0, Math.floor(Date.now() / 1000) - s) : 0; }
  function readyMap() { var m = {}; status.forEach(function (i) { m[i.id] = i.alive && i.healthy; }); return m; }
  function defaultEntry() {
    if (!snapshot) return null;
    for (var i = 0; i < snapshot.web_entries.length; i += 1) if (snapshot.web_entries[i].default) return snapshot.web_entries[i];
    return snapshot.web_entries.length ? snapshot.web_entries[0] : null;
  }
  function setActiveTab(id) {
    document.querySelectorAll('#entries button').forEach(function (b) { b.classList.toggle('active', b.dataset.id === id); });
  }
  // 真正导航到某入口（用户点 tab / auto_open）。只在此处改 iframe.src。
  function loadEntry(entry) {
    if (!entry) return;
    var f = $('frame');
    currentEntryId = entry.id;
    $('placeholder').hidden = true;
    // 同 URL 不重设（点当前 tab 不重载应用）；只有真正换入口才改 iframe.src。
    if (f.getAttribute('src') !== entry.url) f.src = entry.url;
    setActiveTab(entry.id);
  }
  // 状态轮询每 5s 调一次：只重建 tab 与高亮，**绝不**改 iframe.src。
  // 旧实现无条件 showEntry(cur)，会把 iframe 内部深链（shell-open-url 打开的 /hmi/view/x）
  // 每 5s 打回入口根 URL —— HMI 运行页几秒后被弹回画面列表的根因（2026-12-29）。
  function renderEntries() {
    var host = $('entries'); host.innerHTML = '';
    if (!snapshot) return;
    var ready = readyMap();
    snapshot.web_entries.forEach(function (entry) {
      var b = document.createElement('button');
      var ok = !entry.service || ready[entry.service];
      b.disabled = !ok; b.dataset.id = entry.id; b.textContent = entry.title;
      b.title = entry.url + (ok ? '' : '（服务未就绪）');
      b.classList.toggle('active', entry.id === currentEntryId);
      b.onclick = function () { loadEntry(entry); };
      host.appendChild(b);
    });
    var entry = defaultEntry();
    var entryReady = entry && (!entry.service || ready[entry.service]);
    if (snapshot.auto_open && !autoOpened && entryReady) { autoOpened = true; loadEntry(entry); }
  }
  function renderServices() {
    var host = $('service-rows'); host.innerHTML = '';
    status.forEach(function (item) {
      // 常驻控制台（Web 宿主）不列：它不参与「停止全部」，关窗才停。status 里仍保留它——
      // admin/hmi 入口的 service 就是 host，readyMap() 靠它判就绪。
      if (item.resident) return;
      var row = document.createElement('div'); row.className = 'row';
      var dot = document.createElement('span'); dot.className = 'dot ' + (item.alive ? (item.healthy ? 'up' : 'down') : '');
      var name = document.createElement('span'); name.className = 'name'; name.textContent = item.name;
      var meta = document.createElement('span'); meta.className = 'meta';
      meta.textContent = item.alive ? (item.healthy ? '运行中 · 健康' : '运行中 · 健康检查未通过') : '未运行';
      if (item.alive && !item.healthy && item.health) meta.textContent += '（' + item.health + '）';
      if (item.log_tail && (!item.alive || !item.healthy)) meta.title = item.log_tail.join('\n');
      var pid = document.createElement('span'); pid.className = 'pid'; pid.textContent = item.pid ? 'PID ' + item.pid : '—';
      row.appendChild(dot); row.appendChild(name); row.appendChild(meta); row.appendChild(pid); host.appendChild(row);
    });
  }
  function renderTask(task) {
    var panel = $('progress'), busy = $('busy');
    if (task.running) {
      panel.hidden = false; busy.hidden = false;
      $('pstep').textContent = (task.kind === 'stop' ? '停止中' : '启动中 · ' + task.step) + '，本步已 ' + fmtElapsed(task.step_since) + ' 秒';
      $('pmsg').textContent = task.message; $('pmsg').className = 'pmsg';
      $('stop').disabled = true; $('start').disabled = true;
      if (task.ready && !lastReady) refreshStatus();
      lastReady = task.ready; return;
    }
    lastReady = false; busy.hidden = true; $('start').disabled = false; $('stop').disabled = false;
    if (task.outcome) {
      panel.hidden = false;
      $('pstep').textContent = task.outcome === 'ok' ? (task.kind === 'stop' ? '已停止' : '已就绪') : '失败';
      $('pmsg').textContent = task.message; $('pmsg').className = task.outcome === 'ok' ? 'pmsg' : 'pmsg err';
      if (task.outcome !== 'ok') { $('services').hidden = false; showError(task.message); }
    }
  }
  function refreshStatus() {
    api('/status').then(function (d) {
      status = (d && d.services) || []; renderServices(); renderEntries();
      var anyDown = status.some(function (i) { return !i.alive || !i.healthy; });
      $('busy').hidden = !(timer || (snapshot && snapshot.auto_start && autoStarted && !autoOpened && anyDown));
    }).catch(function (e) { showError(String(e)); });
  }
  function poll() {
    if (timer) return;
    timer = setInterval(function () {
      api('/task').then(function (task) {
        renderTask(task);
        if (!task.running) { clearInterval(timer); timer = null; refreshStatus(); }
      }).catch(function (e) { showError(String(e)); });
    }, 900);
  }
  // 「停止全部」只停后台服务。Web 宿主是常驻控制台、不停——它一停本页
  // 就成僵尸（2026-12-29 真机事故：用户「既不能启动也不能停止」，复盘 §九）。宿主活着，所以停止
  // 和启动走同一条路：发请求 → 轮询 /__ctl/task 到结束 → 刷新状态，页面始终可操作、可再启动。
  // 要彻底退出：关闭窗口（[app] close_behavior = "stop" → 壳停全部后退出）或命令行 rsiotctl stop。
  // 不走 Tauri IPC：远程页面能否 invoke 自定义命令在本机无法验证，纯 HTTP 路径才是测过的。
  function begin(kind) {
    clearError(); $('services').hidden = false; $('progress').hidden = false;
    $('pstep').textContent = kind === 'stop' ? '停止中' : '启动中';
    $('pmsg').className = 'pmsg'; $('pmsg').textContent = '';
    api('/' + kind, { method: 'POST' }).then(poll).catch(showFatal);
  }
  function showFatal(e) {
    $('pstep').textContent = '失败'; $('pmsg').className = 'pmsg err'; $('pmsg').textContent = String(e);
  }
  function hideServices() { $('services').hidden = true; }
  // 面板「完全退出」：停止全部后台服务（含 Web 宿主）并关闭桌面程序。远程页不能 invoke 壳的
  // 自定义命令（复盘 §九），所以这里只 POST /__ctl/exit 让宿主落一个标记文件；壳的后台线程看到
  // 标记后走关窗全停同一条路（stop_services 全停 + exit），本页随宿主一起消失是预期。
  // 壳 8 秒内没动（浏览器直开本页 / 壳异常）就提示改用托盘或关窗，不让用户对着死按钮。
  function exitApp() {
    if (!window.confirm('完全退出：停止全部后台服务（含 Web 宿主）并关闭桌面程序？')) return;
    clearError(); $('services').hidden = false; $('progress').hidden = false;
    $('pstep').textContent = '正在退出…'; $('pmsg').className = 'pmsg'; $('pmsg').textContent = '停止全部后台服务并关闭桌面程序';
    $('start').disabled = true; $('stop').disabled = true; $('exit').disabled = true;
    api('/exit', { method: 'POST' }).then(function () {
      setTimeout(function () {
        $('pstep').textContent = '仍在运行'; $('pmsg').className = 'pmsg err';
        $('pmsg').textContent = '壳未响应退出请求（8 秒）。请用托盘右键「完全退出」，或关闭窗口。';
        $('exit').disabled = false;
      }, 8000);
    }).catch(showFatal);
  }

  function showCredentials(cred) {
    if (!cred) return;
    $('cred-user').textContent = cred.username; $('cred-pass').textContent = cred.password;
    $('cred-path').textContent = '凭据文件：' + cred.path + '（0600）';
    $('cred-done').checked = false; $('cred-close').disabled = true; $('cred-modal').hidden = false;
    $('cred-done').onchange = function () { $('cred-close').disabled = !this.checked; };
    $('cred-copy').onclick = function () { if (navigator.clipboard) navigator.clipboard.writeText(cred.password).catch(function () {}); };
    $('cred-close').onclick = function () {
      api('/credentials/dismiss', { method: 'POST' }).then(function () { $('cred-modal').hidden = true; }).catch(function (e) { showError(String(e)); });
    };
  }
  function renderProfileSelect() {
    var wrap = $('profile-wrap'), select = $('profile');
    if (!snapshot || !snapshot.profiles || snapshot.profiles.length === 0 || (snapshot.shell && snapshot.shell.show_profile === false)) { wrap.hidden = true; return; }
    wrap.hidden = false; select.innerHTML = '';
    snapshot.profiles.forEach(function (name) {
      var o = document.createElement('option'); o.value = name; o.textContent = name; o.selected = name === snapshot.profile; select.appendChild(o);
    });
    var coreBase = (snapshot.upstreams && snapshot.upstreams.core) || '';
    select.title = snapshot.profile_remote ? '当前为远端核心：' + coreBase : '当前为本机核心：' + coreBase;
    select.onchange = function () {
      var name = select.value; select.disabled = true; clearError(); $('busy').hidden = false; $('busy').textContent = '切换 profile ' + name + '…';
      api('/profile', { method: 'POST', body: JSON.stringify({ name: name }) }).then(function (report) {
        $('busy').textContent = '已切换到 ' + report.profile + '，正在重载…';
        setTimeout(function () { location.reload(); }, 600);
      }).catch(function (e) { select.disabled = false; $('busy').hidden = true; showError(String(e)); });
    };
  }

  $('start').onclick = function () { begin('start'); };
  $('stop').onclick = function () { begin('stop'); };
  $('exit').onclick = exitApp;
  $('close-services').onclick = hideServices;
  document.addEventListener('keydown', function (e) { if (e.key === 'Escape') hideServices(); });
  $('refresh').onclick = refreshStatus;
  $('toggle-services').onclick = function () { $('services').hidden = !$('services').hidden; };

  // HMI 运行页 `window.open`（同源）：Tauri on_new_window 拦下 → emit `shell-open-url`（需
  // capability remote.urls 覆盖本宿主 origin）→ 在既有 iframe 内导航，不新开 WebView/标签页。
  // 非 Tauri（浏览器直开本页）时该桥缺席，window.open 走浏览器默认行为。
  try {
    if (window.__TAURI__ && window.__TAURI__.event) {
      window.__TAURI__.event.listen('shell-open-url', function (event) {
        var f = $('frame');
        if (f && typeof event.payload === 'string') f.src = event.payload;
      });
    }
  } catch (e) { /* 非 Tauri 环境忽略 */ }

  api('/snapshot').then(function (data) {
    snapshot = data;
    var shell = data.shell || {};
    var labels = shell.labels || {};
    function label(key, fallback) { return labels[key] || fallback; }
    $('title').textContent = data.title || 'Desktop Console';
    if (shell.show_title === false) $('title').style.display = 'none';
    if (shell.show_nav === false) $('entries').style.display = 'none';
    if (shell.show_services === false) $('toggle-services').style.display = 'none';
    if (shell.show_exit === false) $('exit').hidden = true;
    $('toggle-services').textContent = label('services', '服务');
    $('start').textContent = label('start', '启动服务');
    $('stop').textContent = label('stop', '停止全部');
    $('exit').textContent = label('exit', '完全退出');
    $('refresh').textContent = label('refresh', '刷新');
    $('sub').textContent = data.config_path;
    // 文案从配置派生（[shell.labels]；缺省由 core 按 close_behavior 生成），不硬编码其中一种。
    $('close-note').textContent = label('close_note', '');
    renderEntries(); renderProfileSelect(); refreshStatus();
    if (data.credentials) showCredentials(data.credentials);
    // `?booted=1`：顶层窗口由内嵌引导页（bootstrap）在拉起核心链并等宿主健康后导航而来，
    // 这里不要再触发一次 start（否则重复启动任务 / 409）。
    var booted = /[?&]booted=1\b/.test(location.search);
    if (data.auto_start && !autoStarted && !booted) { autoStarted = true; begin('start'); }
    setInterval(function () { if (!timer) refreshStatus(); }, 5000);
  }).catch(function (e) { showError(String(e)); $('sub').textContent = '无法读取配置'; });
})();
