import "@/shims/install";

const startAppDom = document.getElementById("startApp");

// 更改年份
const currentYear = new Date().getFullYear();
const yearDom = document.getElementById("year");
if (yearDom) yearDom.innerHTML = String(currentYear);

startAppDom?.addEventListener("click", () => {
  (window as any).electron?.ipcRenderer.send("win-loaded");
});

window.addEventListener("load", () => {
  setTimeout(() => {
    if (startAppDom) startAppDom.style.opacity = "1";
  }, 3000);
});
