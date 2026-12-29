// 宿主同源外壳页：顶栏切换 Web 入口（单 iframe）+ 后台服务抽屉 + 首启凭据。
// 与 HMI/管理台内容**同源**（都由本宿主 127.0.0.1:21010 提供）——顶层直载本页 +
// iframe 同源 → SameSite=Lax 会话 cookie 正常发送，SSE 不再 401（消除 Tauri 双 origin 跨站）。
// 进程控制经宿主 `/__ctl/*`（webapp-host 转 rsiot-desktop-core，与 rsiotctl 同源）。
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
  // 「停止全部」含 Web 宿主：宿主一停，本页（正是它用 HTTP 提供的）就断。所以**先把界面切到
  // 终态说明，再发停止请求**——不能像 start 那样轮询 /__ctl/task，那个进程马上就没了；更不能
  // 留着一个所有按钮都 connection refused 的僵尸页面（上一版真机实测：用户看到「既不能启动
  // 也不能停止」）。重新启动的契约：关闭窗口 → 重开 rsiot-desktop.exe → 内嵌引导页自动拉起整链。
  // 不走 Tauri IPC：远程页面能否 invoke 自定义命令在本机无法验证，纯 HTTP 路径才是测过的。
  function stopAll() {
    document.body.innerHTML =
      '<div style="display:grid;place-items:center;height:100vh;margin:0;font:14px/1.7 system-ui,Segoe UI,Microsoft YaHei,sans-serif;background:#0f141a;color:#e6edf3;text-align:center">' +
        '<div>' +
          '<div style="font-size:18px;font-weight:600;margin-bottom:10px">正在停止全部后台服务…</div>' +
          '<div style="color:#9fb0c0">包含 Web 宿主——本页面随后会断开，这是预期行为，不是故障。</div>' +
          '<div style="color:#9fb0c0;margin-top:14px">要重新启动：关闭本窗口，再重新打开 rsiot-desktop.exe；<br>启动页会自动拉起全部服务并回到管理台。</div>' +
          '<div style="color:#9fb0c0;margin-top:14px;font-size:12px">命令行等价：rsiotctl stop ／ rsiotctl start</div>' +
        '</div>' +
      '</div>';
    api('/stop', { method: 'POST' }).catch(function () { /* 宿主已停，连接被拒是预期 */ });
  }

  function begin(kind) {
    if (kind === 'stop') return stopAll();
    clearError(); $('services').hidden = false; $('progress').hidden = false;
    $('pstep').textContent = '启动中';
    $('pmsg').className = 'pmsg'; $('pmsg').textContent = '';
    api('/start', { method: 'POST' }).then(poll).catch(showFatal);
  }
  function showFatal(e) {
    $('pstep').textContent = '失败'; $('pmsg').className = 'pmsg err'; $('pmsg').textContent = String(e);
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
    if (!snapshot || !snapshot.profiles || snapshot.profiles.length === 0) { wrap.hidden = true; return; }
    wrap.hidden = false; select.innerHTML = '';
    snapshot.profiles.forEach(function (name) {
      var o = document.createElement('option'); o.value = name; o.textContent = name; o.selected = name === snapshot.profile; select.appendChild(o);
    });
    select.title = snapshot.profile_remote ? '当前为远端核心：' + snapshot.rsiot_base : '当前为本机核心：' + snapshot.rsiot_base;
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
    $('title').textContent = data.title || 'rs-iot 桌面';
    $('sub').textContent = data.config_path;
    $('close-note').textContent = data.close_behavior === 'stop' ? '关闭本窗口会停止全部后台服务。' : '关闭本窗口不会停止服务（后台常驻）；要全停用「停止全部」（含 Web 宿主，之后窗口停在引导页，可随时再启动）。';
    renderEntries(); renderProfileSelect(); refreshStatus();
    if (data.credentials) showCredentials(data.credentials);
    // `?booted=1`：顶层窗口由内嵌引导页（bootstrap）在拉起核心链并等宿主健康后导航而来，
    // 这里不要再触发一次 start（否则重复启动任务 / 409）。
    var booted = /[?&]booted=1\b/.test(location.search);
    if (data.auto_start && !autoStarted && !booted) { autoStarted = true; begin('start'); }
    setInterval(function () { if (!timer) refreshStatus(); }, 5000);
  }).catch(function (e) { showError(String(e)); $('sub').textContent = '无法读取配置'; });
})();
