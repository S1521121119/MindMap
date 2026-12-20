(() => {
  'use strict';
  const $ = (selector) => document.querySelector(selector);
  const app = $('#app'), map = $('#map'), panel = $('#panel'), splitter = $('#splitter');
  const docEl = $('#doc'), panelTitle = $('#panel-title');
  const WIDTH_KEY = 'mindmap-html-panel-width';
  const MIN_PANEL = 280, MIN_MAP = 280;

  let sel = $('li.node.sel');

  const isBranch = (li) => li.classList.contains('branch');
  const isOpen = (li) => li.classList.contains('open');
  const parentOf = (li) => li.parentElement.closest('li.node');
  const kidsOf = (li) => [...li.querySelectorAll(':scope > .kids > li.node')];
  const topLevel = () => [...map.querySelectorAll(':scope > .root > li.node')];
  const siblingsOf = (li) => { const p = parentOf(li); return p ? kidsOf(p) : topLevel(); };
  const labelOf = (li) => li.querySelector(':scope > .label');
  const nameOf = (li) => labelOf(li).querySelector('.name').textContent;
  const docTemplate = (li) => document.getElementById('doc-' + li.dataset.id);

  const visible = (li) => {
    for (let p = parentOf(li); p; p = parentOf(p)) if (!isOpen(p)) return false;
    return true;
  };
  const depth = (li) => {
    let d = 0;
    for (let p = parentOf(li); p; p = parentOf(p)) d++;
    return d;
  };
  const visibleNodes = () => [...map.querySelectorAll('li.node')].filter(visible);

  const setOpen = (li, open) => { if (isBranch(li)) li.classList.toggle('open', open); };
  const setOpenDeep = (li, open) => {
    setOpen(li, open);
    li.querySelectorAll('li.branch').forEach((n) => setOpen(n, open));
  };

  const select = (li) => {
    if (sel) sel.classList.remove('sel');
    sel = li;
    if (sel) sel.classList.add('sel');
  };
  const reveal = (li) => labelOf(li).scrollIntoView({ block: 'nearest', inline: 'nearest' });

  // ---- 文件面板 ----

  const clampWidth = (w) => Math.max(MIN_PANEL, Math.min(w, app.clientWidth - MIN_MAP - splitter.offsetWidth));
  const setWidth = (w) => panel.style.setProperty('--panel-w', clampWidth(w) + 'px');

  const openDoc = (li) => {
    const tpl = docTemplate(li);
    if (!tpl) return;
    const names = [];
    for (let n = li; n; n = parentOf(n)) names.unshift(nameOf(n));
    panelTitle.textContent = names.join(' › ');
    panelTitle.title = names.join(' › ');
    docEl.replaceChildren(tpl.content.cloneNode(true));
    docEl.querySelectorAll('a[href^="http"]').forEach((a) => { a.target = '_blank'; a.rel = 'noopener'; });
    docEl.scrollTop = 0;
    panel.hidden = splitter.hidden = false;
  };
  const closeDoc = () => {
    panel.hidden = splitter.hidden = true;
    map.focus({ preventScroll: true });
  };

  try {
    const saved = parseFloat(localStorage.getItem(WIDTH_KEY));
    if (saved > 0) panel.style.setProperty('--panel-w', saved + 'px');
  } catch (_) { /* 檔案網址可能不給用 localStorage */ }

  const saveWidth = () => {
    try { localStorage.setItem(WIDTH_KEY, String(Math.round(panel.getBoundingClientRect().width))); } catch (_) { /* 同上 */ }
  };
  splitter.addEventListener('pointerdown', (e) => {
    splitter.setPointerCapture(e.pointerId);
    splitter.classList.add('drag');
    e.preventDefault();
  });
  splitter.addEventListener('pointermove', (e) => {
    if (!splitter.hasPointerCapture(e.pointerId)) return;
    setWidth(app.getBoundingClientRect().right - e.clientX - splitter.offsetWidth / 2);
  });
  const endDrag = () => { if (splitter.classList.contains('drag')) { splitter.classList.remove('drag'); saveWidth(); } };
  splitter.addEventListener('pointerup', endDrag);
  splitter.addEventListener('pointercancel', endDrag);

  // ---- 滑鼠 ----

  $('#panel-close').addEventListener('click', closeDoc);

  map.addEventListener('click', (e) => {
    map.focus({ preventScroll: true });
    const label = e.target.closest('.label');
    if (!label) return;
    const li = label.parentElement;
    if (e.target.closest('.exp')) { setOpen(li, !isOpen(li)); return; }
    select(li);
    if (e.target.closest('.doc-icon')) openDoc(li);
  });
  map.addEventListener('dblclick', (e) => {
    const label = e.target.closest('.label');
    if (label && !e.target.closest('.exp')) openDoc(label.parentElement);
  });

  // ---- 鍵盤（規格 §8.2 的單選部分）----

  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      if (!panel.hidden) { closeDoc(); e.preventDefault(); }
      return;
    }
    if (e.ctrlKey || e.altKey || e.metaKey || e.isComposing || panel.contains(e.target)) return;

    const cur = sel && visible(sel) ? sel : null;
    if (e.key === '*' || e.code === 'NumpadDivide') {
      if (cur) setOpenDeep(cur, e.key === '*');
      e.preventDefault();
      return;
    }
    const arrows = ['ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight'];
    if (e.shiftKey && e.key !== 'ArrowLeft' && e.key !== 'ArrowRight') return;
    if (![...arrows, 'Home', 'End', ' ', 'Enter'].includes(e.key)) return;
    e.preventDefault();

    if (!cur) {
      if (e.key === 'ArrowUp' || e.key === 'ArrowDown') {
        const first = visibleNodes()[0];
        if (first) { select(first); reveal(first); }
      }
      return;
    }

    const go = (li) => { if (li) select(li); };
    switch (e.key) {
      case 'ArrowUp':
      case 'ArrowDown': {
        const d = depth(cur);
        const same = visibleNodes().filter((n) => depth(n) === d);
        go(same[same.indexOf(cur) + (e.key === 'ArrowUp' ? -1 : 1)]);
        break;
      }
      case 'ArrowLeft':
        if (!e.shiftKey) go(parentOf(cur));
        else if (isBranch(cur) && isOpen(cur)) setOpen(cur, false);
        else if (parentOf(cur)) { const p = parentOf(cur); select(p); setOpen(p, false); }
        break;
      case 'ArrowRight':
        if (e.shiftKey) setOpen(cur, true);
        else if (isBranch(cur)) { setOpen(cur, true); go(kidsOf(cur)[0]); }
        break;
      case 'Home': go(siblingsOf(cur)[0]); break;
      case 'End': go(siblingsOf(cur).at(-1)); break;
      case ' ': setOpen(cur, !isOpen(cur)); break;
      case 'Enter': openDoc(cur); return;
    }
    reveal(sel);
  });

  map.focus({ preventScroll: true });
  if (sel) reveal(sel);
})();
