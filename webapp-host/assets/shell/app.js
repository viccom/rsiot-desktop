// rsiot-desktop 单窗口壳：顶栏切换 Web 入口（单 iframe）+ 后台服务抽屉 + 首启凭据。
// 不含任何进程管理逻辑：全部经 rsiot-desktop-core 的 Tauri 命令（与 rsiotctl 同源）。
(function () {
  'use strict';

  var invoke = window.__TAURI__.core.invoke;
  var listen = window.__TAURI__.event.listen;
  var $ = function (id) { return document.getElementById(id); };
  var snapshot = null;
  var status = [];
  var timer = null;
  var autoStarted = false;
  var autoOpened = false;
  var lastReady = false;
  var currentEntryId = null;

  function showError(message) {
    var box = $('error');
    box.textContent = message;
    box.hidden = false;
  }

  function clearError() {
    var box = $('error');
    box.hidden = true;
    box.textContent = '';
  }

  function fmtElapsed(since) {
    if (!since) return 0;
    return Math.max(0, Math.floor(Date.now() / 1000) - since);
  }

  function readyMap() {
    var map = {};
    status.forEach(function (item) { map[item.id] = item.alive && item.healthy; });
    return map;
  }

  function defaultEntry() {
    if (!snapshot) return null;
    for (var i = 0; i < snapshot.web_entries.length; i += 1) {
      if (snapshot.web_entries[i].default) return snapshot.web_entries[i];
    }
    return snapshot.web_entries.length ? snapshot.web_entries[0] : null;
  }

  // 单窗口：入口切换 = 改 iframe src（同源共享登录 cookie 与 SSE）。
  function showEntry(entry) {
    if (!entry) return;
    currentEntryId = entry.id;
    var frame = $('frame');
    $('placeholder').hidden = true;
    if (frame.getAttribute('src') !== entry.url) frame.src = entry.url;
    document.querySelectorAll('#entries button').forEach(function (button) {
      button.classList.toggle('active', button.dataset.id === entry.id);
    });
  }

  function openEntry(entry) {
    invoke('open_web_entry', { id: entry.id }).catch(function (error) {
      showError(String(error));
    });
  }

  function renderEntries() {
    var host = $('entries');
    host.innerHTML = '';
    if (!snapshot) return;
    var ready = readyMap();
    snapshot.web_entries.forEach(function (entry) {
      var button = document.createElement('button');
      var ok = !entry.service || ready[entry.service];
      button.disabled = !ok;
      button.dataset.id = entry.id;
      button.textContent = entry.title;
      button.title = entry.url + (ok ? '' : '（服务未就绪）');
      button.classList.toggle('active', entry.id === currentEntryId);
      button.onclick = function () { openEntry(entry); };
      host.appendChild(button);
    });
    // auto_open：默认入口可用后打开一次（iframe 不重复加载）
    var entry = defaultEntry();
    var entryReady = entry && (!entry.service || ready[entry.service]);
    if (snapshot.auto_open && !autoOpened && entryReady) {
      autoOpened = true;
      showEntry(entry);
    }
    if (currentEntryId) {
      var current = snapshot.web_entries.filter(function (e) { return e.id === currentEntryId; })[0];
      if (current && (!current.service || ready[current.service])) showEntry(current);
    }
  }

  function renderServices() {
    var host = $('service-rows');
    host.innerHTML = '';
    status.forEach(function (item) {
      var row = document.createElement('div');
      row.className = 'row';
      var dot = document.createElement('span');
      dot.className = 'dot ' + (item.alive ? (item.healthy ? 'up' : 'down') : '');
      var name = document.createElement('span');
      name.className = 'name';
      name.textContent = item.name;
      var meta = document.createElement('span');
      meta.className = 'meta';
      meta.textContent = item.alive ? (item.healthy ? '运行中 · 健康' : '运行中 · 健康检查未通过') : '未运行';
      if (item.alive && !item.healthy && item.health) meta.textContent += '（' + item.health + '）';
      if (item.log_tail && (!item.alive || !item.healthy)) meta.title = item.log_tail.join('\n');
      var pid = document.createElement('span');
      pid.className = 'pid';
      pid.textContent = item.pid ? 'PID ' + item.pid : '—';
      row.appendChild(dot);
      row.appendChild(name);
      row.appendChild(meta);
      row.appendChild(pid);
      host.appendChild(row);
    });
  }

  function renderTask(task) {
    var panel = $('progress');
    var busy = $('busy');
    if (task.running) {
      panel.hidden = false;
      busy.hidden = false;
      $('pstep').textContent =
        (task.kind === 'stop' ? '停止中' : '启动中 · ' + task.step) +
        '，本步已 ' + fmtElapsed(task.step_since) + ' 秒';
      $('pmsg').textContent = task.message;
      $('pmsg').className = 'pmsg';
      $('stop').disabled = true;
      $('start').disabled = true;
      if (task.ready && !lastReady) refreshStatus();
      lastReady = task.ready;
      return;
    }
    lastReady = false;
    busy.hidden = true;
    $('start').disabled = false;
    $('stop').disabled = false;
    if (task.outcome) {
      panel.hidden = false;
      $('pstep').textContent = task.outcome === 'ok' ? (task.kind === 'stop' ? '已停止' : '已就绪') : '失败';
      $('pmsg').textContent = task.message;
      $('pmsg').className = task.outcome === 'ok' ? 'pmsg' : 'pmsg err';
      if (task.outcome !== 'ok') {
        $('services').hidden = false;
        showError(task.message);
      }
    }
  }

  function refreshStatus() {
    invoke('services_status').then(function (items) {
      status = items || [];
      renderServices();
      renderEntries();
      var anyDown = status.some(function (item) { return !item.alive || !item.healthy; });
      $('busy').hidden = !(timer || (snapshot && snapshot.auto_start && autoStarted && !autoOpened && anyDown));
    }).catch(function (error) {
      showError(String(error));
    });
  }

  function poll() {
    if (timer) return;
    timer = setInterval(function () {
      invoke('task_state_cmd').then(function (task) {
        renderTask(task);
        if (!task.running) {
          clearInterval(timer);
          timer = null;
          refreshStatus();
        }
      }).catch(function (error) {
        showError(String(error));
      });
    }, 900);
  }

  function begin(kind) {
    clearError();
    $('services').hidden = false;
    $('progress').hidden = false;
    $('pstep').textContent = kind === 'stop' ? '停止中' : '启动中';
    $('pmsg').className = 'pmsg';
    $('pmsg').textContent = '';
    invoke(kind, { ids: null }).then(poll).catch(function (error) {
      $('pstep').textContent = '失败';
      $('pmsg').className = 'pmsg err';
      $('pmsg').textContent = String(error);
    });
  }

  function showCredentials(cred) {
    if (!cred) return;
    $('cred-user').textContent = cred.username;
    $('cred-pass').textContent = cred.password;
    $('cred-path').textContent = '凭据文件：' + cred.path + '（0600）';
    $('cred-done').checked = false;
    $('cred-close').disabled = true;
    $('cred-modal').hidden = false;
    $('cred-done').onchange = function () { $('cred-close').disabled = !this.checked; };
    $('cred-copy').onclick = function () {
      var text = cred.password;
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(text).catch(function () {});
      }
    };
    $('cred-close').onclick = function () {
      invoke('dismiss_credentials').then(function () {
        $('cred-modal').hidden = true;
      }).catch(function (error) { showError(String(error)); });
    };
  }

  function renderProfileSelect() {
    var wrap = $('profile-wrap');
    var select = $('profile');
    if (!snapshot || !snapshot.profiles || snapshot.profiles.length === 0) {
      wrap.hidden = true;
      return;
    }
    wrap.hidden = false;
    select.innerHTML = '';
    snapshot.profiles.forEach(function (name) {
      var option = document.createElement('option');
      option.value = name;
      option.textContent = name;
      option.selected = name === snapshot.profile;
      select.appendChild(option);
    });
    select.title = snapshot.profile_remote
      ? '当前为远端核心：' + snapshot.rsiot_base
      : '当前为本机核心：' + snapshot.rsiot_base;
    select.onchange = function () {
      var name = select.value;
      select.disabled = true;
      clearError();
      $('busy').hidden = false;
      $('busy').textContent = '切换 profile ' + name + '…';
      invoke('set_profile', { name: name }).then(function (report) {
        // 切换已重写 host.toml 并按需重启宿主；重载外壳页以刷新快照与 iframe
        $('busy').textContent = '已切换到 ' + report.profile + '，正在重载…';
        setTimeout(function () { location.reload(); }, 400);
      }).catch(function (error) {
        select.disabled = false;
        $('busy').hidden = true;
        showError(String(error));
      });
    };
  }

  $('start').onclick = function () { begin('start'); };
  $('stop').onclick = function () { begin('stop'); };
  $('refresh').onclick = refreshStatus;
  $('toggle-services').onclick = function () { $('services').hidden = !$('services').hidden; };

  // Rust 侧 open_web_entry 校验服务就绪后回发事件 → 单窗口内切 iframe。
  listen('web-entry', function (event) {
    clearError();
    showEntry(event.payload);
  }).catch(function (error) { showError(String(error)); });

  // HMI/管理台内 `window.open`（同源）→ Tauri on_new_window 拦下并回发此事件：
  // 在既有 iframe 内导航（不新开 WebView/标签页）。
  listen('shell-open-url', function (event) {
    var frame = $('frame');
    if (frame && typeof event.payload === 'string') frame.src = event.payload;
  }).catch(function () {});

  invoke('snapshot').then(function (data) {
    snapshot = data;
    $('title').textContent = data.title || 'rs-iot 桌面';
    $('sub').textContent = data.config_path;
    $('close-note').textContent = data.close_behavior === 'stop'
      ? '关闭本窗口会停止全部后台服务。'
      : '关闭本窗口不会停止服务（后台常驻）；停止请点「停止全部」。';
    renderEntries();
    renderProfileSelect();
    refreshStatus();
    invoke('initial_credentials').then(showCredentials).catch(function () {});
    if (data.auto_start && !autoStarted) {
      autoStarted = true;
      begin('start');
    }
    setInterval(function () { if (!timer) refreshStatus(); }, 5000);
  }).catch(function (error) {
    showError(String(error));
    $('sub').textContent = '无法读取配置';
  });
})();
