// Run after opening the app in an isolated agent-browser session:
// agent-browser --session oxy-statusbar eval --stdin < scripts/browser/statusbar.browser.js
(() => {
  const footer = document.querySelector('footer.statusbar:has(.statusbar__thumbnail-controls)').cloneNode(true);
  const directory = footer.querySelector('.statusbar__asset-directory');
  const controls = footer.querySelector('.statusbar__thumbnail-controls');
  const count = controls.previousElementSibling;
  const selection = controls.nextElementSibling;
  directory.textContent = '/相册/2026/很长的文件夹名称/'.repeat(12);
  footer.style.cssText = 'position:fixed;left:0;bottom:0;height:28px';
  document.body.append(footer);

  try {
    for (const width of [710, 360]) {
      footer.style.width = `${width}px`;
      for (const [photoCount, selectedCount] of [['– / 0 张照片', '0 已选'], ['1 / 12,345 photos', '999 selected']]) {
        count.textContent = photoCount;
        selection.textContent = selectedCount;
        for (const label of [count, selection]) {
          const range = document.createRange();
          range.selectNodeContents(label);
          const lines = new Set(Array.from(range.getClientRects(), (rect) => rect.top));
          if (lines.size !== 1) throw new Error(`${label.textContent} wrapped at ${width}px`);
        }
        if (directory.scrollWidth <= directory.clientWidth) throw new Error(`Long path did not truncate at ${width}px`);
        if (footer.scrollWidth > footer.clientWidth) throw new Error(`Status bar overflowed at ${width}px`);
      }
    }
    return 'Status bar fits on one line at 710px and 360px';
  } finally {
    footer.remove();
  }
})();
