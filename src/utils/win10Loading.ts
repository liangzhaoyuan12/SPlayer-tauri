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

const enhanceLoading = (el: Element) => {
  if (el.classList.contains("win10-loading-host")) return;
  el.classList.add("win10-loading-host");
  const wrapper = document.createElement("div");
  wrapper.className = "win10-loading";
  wrapper.setAttribute("aria-hidden", "true");
  wrapper.innerHTML = WIN10_LOADING_HTML;
  el.appendChild(wrapper);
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
