const sectionMenu = document.querySelector(".mobile-sections");
if (sectionMenu) {
  const summary = sectionMenu.querySelector("summary");
  document.addEventListener("click", (event) => {
    if (sectionMenu.open && (!sectionMenu.contains(event.target) || event.target.closest("a"))) {
      sectionMenu.open = false;
    }
  });
  document.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && sectionMenu.open) {
      sectionMenu.open = false;
      summary.focus();
    }
  });
  matchMedia("(min-width: 741px)").addEventListener("change", () => {
    sectionMenu.open = false;
  });
}

// Match only packaged desktop targets. Keep the complete release page as the default.
const release = "0.1.3";
const downloads =
  "https://github.com/zchen654/kithscope/releases/download/v" +
  release +
  "/Kithscope-" +
  release +
  "-";

function platformPackage() {
  const { userAgent: ua, userAgentData: hints, maxTouchPoints } = navigator;
  const os = hints?.platform || navigator.platform || "";
  if (hints?.mobile || /Android|iPhone|iPad|iPod|CrOS/i.test(ua)) return;
  if (/Mac/i.test(os) && maxTouchPoints === 0) {
    return ["macos-arm64.dmg", "Download for macOS", "macOS 14+ · Apple silicon"];
  }
  if (/Win/i.test(os) && /x64|Win64|WOW64/i.test(ua) && !/aarch64|arm64/i.test(ua)) {
    return ["experimental-windows-x64.zip", "Download for Windows", "Windows x64 · Experimental"];
  }
  if (/Linux/i.test(os) && /Ubuntu/i.test(ua) && /x86_64|amd64|x64/i.test(os + " " + ua)) {
    return [
      "experimental-ubuntu24.04-amd64.deb",
      "Get Ubuntu package",
      "Ubuntu 24.04 amd64 · Experimental",
    ];
  }
}
const desktopPackage = platformPackage();
if (desktopPackage) {
  const [file, label, info] = desktopPackage;
  for (const link of document.querySelectorAll("a.download")) {
    link.href = downloads + file;
    link.setAttribute(
      "aria-label",
      (link.closest(".head-actions") ? "Download Kithscope" : label) + " · " + info,
    );
    link.title = info;
  }
  const downloadLabel = document.querySelector("[data-download-label]");
  if (downloadLabel) {
    downloadLabel.textContent = label;
    document.querySelector(".platform-line").textContent = info;
    document.querySelector("[data-all-platforms]").hidden = false;
  }
}
