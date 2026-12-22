// 将 naive-ui 的加载图标（n-spin / n-button loading / message.loading 等）统一替换为 Win10 风格转圈动画
// demo 结构：<div class="loading"><i><span>*6</span></i></div>

const WIN10_LOADING_HTML = `
  <div class="loading">
    <i>
      <span></span>
      <span></span>
      <span></span>
      <span></span>
      <span></span>
      <span></span>
    </i>
  </div>
`;

const LOADING_HOST_SELECTOR = ".n-base-loading";
// naive-ui 在处于加载态时会渲染该节点，非加载态则只渲染 placeholder（如下拉箭头、按钮内容）
const LOADING_ACTIVE_SELECTOR = ":scope > .n-base-loading__transition-wrapper";
const LOADING_ACTIVE_CLASS = "win10-loading-active";

const syncLoadingState = (el: Element) => {
  const active = el.querySelector(LOADING_ACTIVE_SELECTOR) !== null;
  el.classList.toggle(LOADING_ACTIVE_CLASS, active);
};

const enhanceLoading = (el: Element) => {
  if (el.classList.contains("win10-loading-host")) return;
  el.classList.add("win10-loading-host");
  const wrapper = document.createElement("div");
  wrapper.className = "win10-loading";
  wrapper.setAttribute("aria-hidden", "true");
  wrapper.innerHTML = WIN10_LOADING_HTML;
  el.appendChild(wrapper);

  // 部分组件（如 Select / Cascader）的 NBaseLoading 会常驻 DOM，
  // 仅通过 show 在加载图标与占位内容之间切换，因此需要同步显隐状态
  syncLoadingState(el);
  new MutationObserver(() => syncLoadingState(el)).observe(el, {
    childList: true,
  });
};

const scanLoadings = (root: ParentNode) => {
  if (root instanceof Element && root.matches(LOADING_HOST_SELECTOR)) {
    enhanceLoading(root);
  }
  root
    .querySelectorAll?.(`${LOADING_HOST_SELECTOR}:not(.win10-loading-host)`)
    .forEach(enhanceLoading);
};

/**
 * 监听整个文档，自动为所有 naive-ui 加载图标注入 Win10 风格动画
 */
export const setupWin10Loading = () => {
  scanLoadings(document);
  const observer = new MutationObserver((mutations) => {
    for (const mutation of mutations) {
      mutation.addedNodes.forEach((node) => {
        if (node instanceof Element) scanLoadings(node);
      });
    }
  });
  observer.observe(document.documentElement, { childList: true, subtree: true });
};
