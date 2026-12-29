// 冷启动引导页（Tauri 内嵌，tauri.localhost）：宿主尚在启动时，窗口不能直接指向
// http://127.0.0.1:21010/__shell——那正是要由壳来启动的服务本身（鸡生蛋死锁 → Windows
// 实测「127.0.0.1 拒绝连接」）。本页经 Tauri invoke 拉起服务并显示进度，宿主健康后由
// Rust `enter_shell` 把**顶层窗口**导航到宿主同源外壳页（此后 cookie/SSE 同源）。
(function () {
  'use strict';
  var invoke = window.__TAURI__.core.invoke;
  var $ = function (id) { return document.getElementById(id); };
  var HOST_SERVICE = 'host';
  var entered = false;
  var waiting = false;

  function showError(m) { $('error').textContent = String(m); $('error').hidden = false; }
  function clearError() { $('error').hidden = true; $('error').textContent = ''; }
  function setStep(m) { if (m) $('step').textContent = m; }

  function hostHealthy() {
    return invoke('services_status').then(function (items) {
      for (var i = 0; i < (items || []).length; i += 1) {
        var s = items[i];
        if (s.id === HOST_SERVICE && s.alive && s.healthy) return true;
      }
      return false;
    });
  }

  function enterShell() {
    if (entered) return Promise.resolve();
    entered = true;
    return invoke('enter_shell');
  }

  function wait() {
    if (waiting) return;
    waiting = true;
    (function tick() {
      if (entered) return;
      invoke('task_state_cmd').then(function (task) {
        if (task && task.message) setStep(task.message);
        return hostHealthy().then(function (ok) {
          if (ok) return enterShell();
          if (task && !task.running && task.outcome === 'failed') {
            showError(task.message || '启动失败');
            $('retry').hidden = false;
            waiting = false;
            return;
          }
          setTimeout(tick, 600);
        });
      }).catch(function () {
        // 服务状态查询瞬时报错（服务尚未落盘等）→ 继续等
        setTimeout(tick, 800);
      });
    })();
  }

  function startServices() {
    clearError();
    $('retry').hidden = true;
    setStep('正在启动后台服务…');
    invoke('start', { ids: null }).catch(function (e) {
      // 已有任务在跑时忽略，继续轮询任务状态
      if (String(e).indexOf('已有任务') < 0) {
        showError(e);
        $('retry').hidden = false;
      }
    });
    wait();
  }

  function boot() {
    invoke('snapshot').then(function (snap) {
      if (snap && snap.title) $('title').textContent = snap.title;
      return hostHealthy().then(function (ok) {
        if (ok) return enterShell();
        if (snap && snap.auto_start) return startServices();
        setStep('后台服务未启动');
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
