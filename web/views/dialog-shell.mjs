// 各模态对话框共用的外壳工具：原生 <dialog> 的 top-layer 进出场动画、轻点遮罩关闭（含 Safari 回退）、
// 关闭按钮、手机拖拽把手，以及连续打开对话框时立即清理正在退场中的旧对话框。
// 模块顶层不访问 window / document 等浏览器全局对象，也不引入其他模块。

export const CLOSE_ICON = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" aria-hidden="true"><path d="M6 6l12 12M18 6 6 18"/></svg>';
export const CHEVRON_ICON = '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="m6 9 6 6 6-6"/></svg>';

const EXIT_CAP_MS = 240;
let supportsDisplayTransition;

/** 探测浏览器是否真正支持 display 离散过渡（避开 Firefox 129+ CSS.supports 假阳性） */
export function canTransitionDisplay() {
  if (supportsDisplayTransition !== undefined) return supportsDisplayTransition;
  if (!globalThis.CSS?.supports?.('transition-behavior', 'allow-discrete') || !globalThis.document?.body) {
    return false;
  }
  const probe = document.createElement('div');
  probe.style.cssText = 'transition: display 1s allow-discrete !important; display: block;';
  document.body.appendChild(probe);
  getComputedStyle(probe).display;
  probe.style.display = 'none';
  supportsDisplayTransition = getComputedStyle(probe).display === 'block';
  probe.remove();
  return supportsDisplayTransition;
}

/** 是否支持原生 top-layer 退场动画（同时需要 overlay 与离散 display 过渡） */
export function supportsTopLayerExit() {
  return Boolean(globalThis.CSS?.supports?.('overlay', 'auto') && canTransitionDisplay());
}

/** 立即移除仍在退场动画中的旧对话框，避免连续弹出两个 <dialog> 时同时出现在 DOM 里 */
export function flushClosingDialogs() {
  if (!globalThis.document) return;
  for (const old of document.querySelectorAll('dialog[data-closing]')) {
    old.dispatchEvent(new CustomEvent('am-dlg-flush'));
    if (old.isConnected) {
      if (old.open) old.close();
      old.remove();
    }
  }
}

/**
 * 为原生 <dialog> 挂载统一的关闭、轻点遮罩与动画行为。
 * lightDismiss：初始是否允许点击对话框外部（遮罩）关闭；运行中需要防误触时可通过 setLightDismiss(false) 临时关闭。
 * onBeforeClose：开始关闭时同步调用（如立即中止网络请求）。
 * onAfterClose：DOM 移除后调用（如解析 Promise）。
 */
export function prepareModal(dialog, { lightDismiss = true, onBeforeClose, onAfterClose } = {}) {
  flushClosingDialogs();
  dialog.setAttribute('closedby', lightDismiss ? 'any' : 'closerequest');

  let closing = false;
  let cleaned = false;
  let beforeCalled = false;
  let resolveClose = null;
  let closePromise = null;

  const runBeforeClose = () => {
    if (beforeCalled) return;
    beforeCalled = true;
    onBeforeClose?.();
  };

  const finish = () => {
    if (cleaned) return;
    cleaned = true;
    delete dialog.dataset.closing;
    dialog.remove();
    onAfterClose?.();
    resolveClose?.();
  };

  const waitAnimations = async () => {
    const animations = typeof dialog.getAnimations === 'function' ? dialog.getAnimations({ subtree: true }) : [];
    if (!animations.length) return;
    await Promise.race([
      Promise.allSettled(animations.map((a) => a.finished)),
      new Promise((resolve) => setTimeout(resolve, EXIT_CAP_MS)),
    ]);
  };

  const reducedMotion = () => typeof matchMedia === 'function' && matchMedia('(prefers-reduced-motion: reduce)').matches;

  function close({ immediate = false } = {}) {
    if (cleaned) return Promise.resolve();
    if (closing) {
      if (immediate) {
        if (dialog.open) dialog.close();
        finish();
      }
      return closePromise;
    }
    closing = true;
    closePromise = new Promise((resolve) => { resolveClose = resolve; });
    runBeforeClose();
    dialog.dataset.closing = '';
    dialog.inert = true;

    if (immediate || !dialog.isConnected || reducedMotion()) {
      if (dialog.open) dialog.close();
      finish();
      return closePromise;
    }

    if (supportsTopLayerExit()) {
      if (dialog.open) dialog.close();
      void waitAnimations().then(finish);
      return closePromise;
    }

    // Firefox / Safari 回退：先保持 [open] 在 top layer 中完成退场动画，再真正 close 与移除
    void waitAnimations().then(() => {
      if (cleaned) return;
      delete dialog.dataset.closing;
      if (dialog.open) dialog.close();
      finish();
    });
    return closePromise;
  }

  // 被新对话框挤掉时立即完成清理，确保 Promise 与 DOM 状态一致
  dialog.addEventListener('am-dlg-flush', () => {
    runBeforeClose();
    if (dialog.open) dialog.close();
    finish();
  });

  // Esc 与原生 closedby="any" 遮罩点击走统一退场动画
  dialog.addEventListener('cancel', (event) => {
    event.preventDefault();
    void close();
  });

  // 兜底：若有代码直接调用 dialog.close()，依然执行停止逻辑与移除节点
  dialog.addEventListener('close', () => {
    if (!closing) void close();
  });

  // 不支持 closedby 属性的浏览器（如 Safari）：用坐标判断点击遮罩，且按下与抬起都在外部才关闭（避免输入框拖选误关）
  if (typeof HTMLDialogElement !== 'undefined' && !('closedBy' in HTMLDialogElement.prototype)) {
    let pressedOutside = false;
    const outside = (event) => {
      const r = dialog.getBoundingClientRect();
      return event.clientX < r.left || event.clientX > r.right || event.clientY < r.top || event.clientY > r.bottom;
    };
    dialog.addEventListener('pointerdown', (event) => {
      pressedOutside = dialog.getAttribute('closedby') === 'any' && outside(event);
    });
    dialog.addEventListener('pointerup', (event) => {
      if (pressedOutside && dialog.getAttribute('closedby') === 'any' && outside(event)) void close();
      pressedOutside = false;
    });
  }

  return {
    close,
    setLightDismiss(enabled) {
      dialog.setAttribute('closedby', enabled ? 'any' : 'closerequest');
    },
    closeButton(label) {
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'dlg-close';
      button.innerHTML = CLOSE_ICON;
      if (label) {
        button.title = label;
        button.setAttribute('aria-label', label);
      }
      button.addEventListener('click', () => { void close(); });
      return button;
    },
    grabber() {
      const node = document.createElement('div');
      node.className = 'dlg-grabber';
      node.setAttribute('aria-hidden', 'true');
      node.append(document.createElement('span'));
      return node;
    },
  };
}
