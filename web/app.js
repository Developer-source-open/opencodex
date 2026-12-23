'use strict';

(function () {
  const SVG_NS = 'http://www.w3.org/2000/svg';

  const state = {
    booted: false,
    settings: null,
    projects: [],
    threads: [],
    dataDir: '',
    homeDir: '',
    version: '',
    homeProjectId: null,
    currentThreadId: null,
    thread: null,
    threadError: null,
    loadingThread: false,
    routeSeq: 0,
    reloadSeq: 0,
    appliedReloadSeq: 0,
    diffSeq: 0,
    sidePane: null,
    sideScope: 'unstaged',
    diff: null,
    terminalRuns: {},
    terminalDrafts: {},
    terminalFocus: false,
    paneScrollTop: 0,
    paneKey: '',
    models: null,
    modelsLoading: false,
    modelsError: null,
    modelFilter: '',
    openTools: new Set(),
    pendingStream: new Set(),
    streamRaf: null,
    collapsedDiff: {},
    collapsedProjects: {},
    drafts: {},
    composerKey: 'new',
    sending: false,
    approvalBusy: false,
    autoScroll: true,
    sidebarFilter: '',
    sidebarCollapsed: false,
    mobileSidebar: false,
    modal: null,
    popover: null,
    es: null,
    esRetries: 0,
    lastFsPath: null,
    lastCommitMessage: '',
    gitTimers: {},
    reloadTimer: null,
    el: {},
  };

  /* ---------- DOM helpers ---------- */

  function appendChildren(el, children) {
    for (const child of children) {
      if (child === null || child === undefined || child === false || child === true) continue;
      if (Array.isArray(child)) appendChildren(el, child);
      else if (child instanceof Node) el.appendChild(child);
      else el.appendChild(document.createTextNode(String(child)));
    }
  }

  function h(tag, props, ...children) {
    const el = document.createElement(tag);
    if (props) {
      for (const [key, value] of Object.entries(props)) {
        if (value === null || value === undefined || value === false) continue;
        if (key === 'class') el.className = value;
        else if (key === 'text') el.textContent = value;
        else if (key === 'html') el.innerHTML = value;
        else if (key === 'dataset') Object.assign(el.dataset, value);
        else if (key === 'style' && typeof value === 'object') Object.assign(el.style, value);
        else if (key.startsWith('on') && typeof value === 'function') el.addEventListener(key.slice(2).toLowerCase(), value);
        else if (key === 'for') el.htmlFor = value;
        else if (key in el && !key.startsWith('aria-') && !key.startsWith('data-')) {
          try { el[key] = value; } catch (_) { el.setAttribute(key, value === true ? '' : String(value)); }
        } else el.setAttribute(key, value === true ? '' : String(value));
      }
    }
    appendChildren(el, children);
    return el;
  }

  function button(props, ...children) {
    return h('button', Object.assign({ type: 'button' }, props || {}), ...children);
  }

  function icon(name, cls) {
    const svg = document.createElementNS(SVG_NS, 'svg');
    svg.setAttribute('class', 'icon' + (cls ? ' ' + cls : ''));
    svg.setAttribute('aria-hidden', 'true');
    const use = document.createElementNS(SVG_NS, 'use');
    use.setAttribute('href', '#i-' + name);
    svg.appendChild(use);
    return svg;
  }

  function iconHtml(name) {
    return '<svg class="icon" aria-hidden="true"><use href="#i-' + name + '"></use></svg>';
  }

  function escapeHtml(value) {
    return String(value).replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  }

  /* ---------- Markdown ---------- */

  function renderInline(text) {
    const codes = [];
    let s = String(text).replace(/`([^`\n]+)`/g, (m, c) => {
      codes.push(c);
      return '\u0001' + (codes.length - 1) + '\u0001';
    });
    s = escapeHtml(s);
    s = s.replace(/\[([^\]\n]+)\]\(([^)\s]+)\)/g, (m, label, url) => {
      const raw = url.replace(/&amp;/g, '&');
      if (!/^(https?:|mailto:)/i.test(raw)) return m;
      return '<a href="' + url + '" target="_blank" rel="noopener noreferrer">' + label + '</a>';
    });
    s = s.replace(/\*\*([^*\n]+)\*\*/g, '<strong>$1</strong>');
    s = s.replace(/__([^_\n]+)__/g, '<strong>$1</strong>');
    s = s.replace(/(^|[^*\w])\*([^*\n]+)\*/g, '$1<em>$2</em>');
    s = s.replace(/~~([^~\n]+)~~/g, '<del>$1</del>');
    s = s.replace(/\u0001(\d+)\u0001/g, (m, i) => '<code>' + escapeHtml(codes[Number(i)]) + '</code>');
    return s;
  }

  function renderMarkdown(src) {
    if (!src) return '';
    let s = String(src).replace(/\r\n?/g, '\n');
    const blocks = [];
    s = s.replace(/```([^\n`]*)\n?([\s\S]*?)(?:```|$)/g, (m, lang, code) => {
      blocks.push({ lang: String(lang).trim().slice(0, 40), code: code.replace(/\n$/, '') });
      return '\n\u0002' + (blocks.length - 1) + '\u0002\n';
    });
    const lines = s.split('\n');
    let html = '';
    let para = [];
    let list = null;
    const flushPara = () => {
      if (!para.length) return;
      html += '<p>' + para.map(renderInline).join('<br>') + '</p>';
      para = [];
    };
    const flushList = () => {
      if (!list) return;
      html += '<' + list.tag + '>' + list.items.map((it) => '<li>' + renderInline(it) + '</li>').join('') + '</' + list.tag + '>';
      list = null;
    };
    const flushAll = () => { flushPara(); flushList(); };
    for (let i = 0; i < lines.length; i++) {
      const line = lines[i];
      const codeMatch = /^\u0002(\d+)\u0002$/.exec(line.trim());
      if (codeMatch) {
        flushAll();
        const b = blocks[Number(codeMatch[1])];
        if (b) {
          html += '<div class="code-block"><div class="code-head"><span>' + escapeHtml(b.lang || 'code') + '</span><button type="button" class="copy-code">' + iconHtml('copy') + '<span class="copy-label">Copy</span></button></div><pre><code>' + escapeHtml(b.code) + '</code></pre></div>';
        }
        continue;
      }
      if (!line.trim()) { flushAll(); continue; }
      const heading = /^(#{1,6})\s+(.*)$/.exec(line);
      if (heading) {
        flushAll();
        const level = Math.min(heading[1].length, 4);
        html += '<h' + level + '>' + renderInline(heading[2].replace(/\s+#+\s*$/, '')) + '</h' + level + '>';
        continue;
      }
      if (/^\s*(---|\*\*\*|___)\s*$/.test(line)) { flushAll(); html += '<hr>'; continue; }
      if (/^\s*>/.test(line)) {
        flushAll();
        const quote = [];
        while (i < lines.length && /^\s*>/.test(lines[i])) { quote.push(lines[i].replace(/^\s*>\s?/, '')); i++; }
        i--;
        html += '<blockquote>' + quote.map(renderInline).join('<br>') + '</blockquote>';
        continue;
      }
      const ul = /^\s*[-*+]\s+(.*)$/.exec(line);
      const ol = /^\s*(\d+)[.)]\s+(.*)$/.exec(line);
      if (ul || ol) {
        flushPara();
        const tag = ul ? 'ul' : 'ol';
        if (list && list.tag !== tag) flushList();
        if (!list) list = { tag, items: [] };
        let item = ul ? ul[1] : ol[2];
        item = item.replace(/^\[ \]\s+/, '☐ ').replace(/^\[[xX]\]\s+/, '☑ ');
        list.items.push(item);
        continue;
      }
      flushList();
      para.push(line);
    }
    flushAll();
    return html;
  }

  /* ---------- API ---------- */

  async function api(path, options) {
    const opts = options || {};
    const init = { method: opts.method || 'GET', headers: {} };
    if (opts.body !== undefined) {
      init.headers['Content-Type'] = 'application/json';
      init.body = JSON.stringify(opts.body);
    }
    let res;
    try {
      res = await fetch(path, init);
    } catch (_) {
      const err = new Error('Could not reach the local OpenCodex server. Is it still running?');
      err.status = 0;
      throw err;
    }
    const text = await res.text();
    let data = null;
    try { data = text ? JSON.parse(text) : null; } catch (_) { data = null; }
    if (!res.ok) {
      const message = (data && (data.error || data.message)) || ('Request failed (' + res.status + ')');
      const err = new Error(message);
      err.status = res.status;
      throw err;
    }
    return data;
  }

  /* ---------- Utilities ---------- */

  function projectById(id) {
    return state.projects.find((p) => p.id === id) || null;
  }

  function defaultHomeProject() {
    if (!state.projects.length) return null;
    return [...state.projects].sort((a, b) => (b.last_opened_at || 0) - (a.last_opened_at || 0))[0];
  }

  function activeProject() {
    if (state.thread) return projectById(state.thread.project_id);
    if (state.currentThreadId) return null;
    return projectById(state.homeProjectId) || null;
  }

  function currentModel() {
    if (state.thread) return state.thread.model;
    return state.settings ? state.settings.model : '';
  }

  function currentPermission() {
    if (state.thread) return state.thread.permission_mode || 'default';
    return (state.settings && state.settings.permission_mode) || 'default';
  }

  function summaryFromView(view) {
    return {
      id: view.id, project_id: view.project_id, title: view.title, model: view.model,
      permission_mode: view.permission_mode, created_at: view.created_at, updated_at: view.updated_at,
      running: !!view.running, pending_approval: view.pending_approval || null,
    };
  }

  function mergeSummary(summary) {
    const idx = state.threads.findIndex((t) => t.id === summary.id);
    if (idx >= 0) state.threads[idx] = Object.assign({}, state.threads[idx], summary);
    else state.threads.unshift(summary);
  }

  function updateSummary(id, patch) {
    const idx = state.threads.findIndex((t) => t.id === id);
    if (idx >= 0) state.threads[idx] = Object.assign({}, state.threads[idx], patch);
  }

  function relativeTime(ms) {
    const diff = Math.max(0, Date.now() - (ms || 0));
    if (diff < 60000) return 'now';
    const mins = Math.floor(diff / 60000);
    if (mins < 60) return mins + 'm';
    const hours = Math.floor(mins / 60);
    if (hours < 24) return hours + 'h';
    const days = Math.floor(hours / 24);
    if (days < 7) return days + 'd';
    try { return new Date(ms).toLocaleDateString(undefined, { month: 'short', day: 'numeric' }); } catch (_) { return days + 'd'; }
  }

  function formatWorked(ms) {
    const total = Math.round(ms / 1000);
    if (total < 60) return Math.max(1, total) + 's';
    const mins = Math.floor(total / 60);
    const secs = total % 60;
    if (mins < 60) return secs ? mins + 'm ' + secs + 's' : mins + 'm';
    const hours = Math.floor(mins / 60);
    const rem = mins % 60;
    return rem ? hours + 'h ' + rem + 'm' : hours + 'h';
  }

  function formatDuration(ms) {
    if (ms === null || ms === undefined) return '';
    if (ms < 1000) return Math.round(ms) + 'ms';
    if (ms < 60000) return (ms / 1000).toFixed(1) + 's';
    const mins = Math.floor(ms / 60000);
    const secs = Math.round((ms % 60000) / 1000);
    return mins + 'm ' + secs + 's';
  }

  function toast(message, isError) {
    const root = document.getElementById('toast-root');
    if (!root) return;
    while (root.children.length >= 3) root.firstChild.remove();
    const el = h('div', { class: 'toast' + (isError ? ' error' : ''), text: String(message) });
    root.appendChild(el);
    setTimeout(() => { el.remove(); }, isError ? 5200 : 3400);
  }

  async function copyText(text) {
    try {
      if (navigator.clipboard && window.isSecureContext) {
        await navigator.clipboard.writeText(text);
        return true;
      }
    } catch (_) { /* fall through */ }
    try {
      const ta = document.createElement('textarea');
      ta.value = text;
      ta.setAttribute('readonly', '');
      ta.style.position = 'fixed';
      ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.select();
      const ok = document.execCommand('copy');
      ta.remove();
      return ok;
    } catch (_) { return false; }
  }

  /* ---------- Theme ---------- */

  function applyTheme() {
    const theme = state.settings && state.settings.theme === 'light' ? 'light' : 'dark';
    document.documentElement.setAttribute('data-theme', theme);
    if (state.el.themeBtn) {
      const next = theme === 'dark' ? 'Light' : 'Dark';
      state.el.themeBtn.replaceChildren(icon(theme === 'dark' ? 'sun' : 'moon'));
      state.el.themeBtn.title = 'Switch to ' + next.toLowerCase() + ' theme';
      state.el.themeBtn.setAttribute('aria-label', 'Switch to ' + next.toLowerCase() + ' theme');
    }
  }

  async function toggleTheme() {
    if (!state.settings) return;
    const next = state.settings.theme === 'light' ? 'dark' : 'light';
    state.settings.theme = next;
    applyTheme();
    try {
      state.settings = await api('/api/settings', { method: 'PATCH', body: { theme: next } });
      applyTheme();
    } catch (e) {
      state.settings.theme = next === 'light' ? 'dark' : 'light';
      applyTheme();
      toast(e.message, true);
    }
  }

  /* ---------- Shell ---------- */

  function buildShell() {
    const root = document.getElementById('app');
    root.replaceChildren();

    const logo = h('span', { class: 'logo-mark' });
    logo.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9.2 8.2 5.8 12l3.4 3.8M14.8 8.2 18.2 12l-3.4 3.8"/></svg>';

    const collapseBtn = h('button', { type: 'button', class: 'icon-btn small', title: 'Collapse sidebar', 'aria-label': 'Collapse sidebar', onclick: toggleSidebarCollapse }, icon('panel'));
    const newThreadRow = button({ class: 'nav-row', onclick: () => goNewThread() }, icon('plus'), h('span', { class: 'nav-title', text: 'New thread' }));
    const searchInput = h('input', { type: 'text', placeholder: 'Search threads', spellcheck: false, autocomplete: 'off', 'aria-label': 'Search threads' });
    searchInput.addEventListener('input', () => { state.sidebarFilter = searchInput.value; renderSidebarList(); });
    const sidebarList = h('nav', { class: 'sidebar-nav', 'aria-label': 'Projects and threads' });
    const settingsRow = button({ class: 'nav-row', onclick: openSettings }, icon('settings'), h('span', { class: 'nav-title', text: 'Settings' }));
    const themeBtn = h('button', { type: 'button', class: 'icon-btn small', title: 'Switch theme', 'aria-label': 'Switch theme', onclick: toggleTheme }, icon('sun'));

    const sidebar = h('aside', { class: 'sidebar' },
      h('div', { class: 'sidebar-top' },
        h('div', { class: 'brand' }, logo, h('span', { class: 'brand-name', text: 'OpenCodex' })),
        collapseBtn
      ),
      newThreadRow,
      h('div', { class: 'sidebar-search' }, icon('search'), searchInput),
      sidebarList,
      h('div', { class: 'sidebar-footer' }, settingsRow, themeBtn)
    );

    const scrim = h('div', { class: 'sidebar-scrim', onclick: () => { state.mobileSidebar = false; renderAppClasses(); } });

    const topbar = h('header', { class: 'topbar' });
    const scroll = h('div', { class: 'thread-scroll' });
    const content = h('div', { class: 'thread-content' });
    scroll.appendChild(content);
    scroll.addEventListener('scroll', () => { state.autoScroll = isNearBottom(); });

    const textarea = h('textarea', { class: 'composer-input', rows: 1, spellcheck: true, placeholder: 'Describe a task…' });
    const modelLabel = h('span', { class: 'model-label', text: '' });
    const modelBtn = h('button', { type: 'button', class: 'model-btn', title: 'Choose model', onclick: () => openModelPopover(modelBtn) }, icon('sparkles'), modelLabel, icon('chevron-down', 'chevron'));
    const sendBtn = h('button', { type: 'button', class: 'send-btn', title: 'Send', 'aria-label': 'Send', onclick: () => sendMessage() }, icon('arrow-up'));
    const statusbar = h('div', { class: 'statusbar' });

    const composer = h('div', { class: 'composer' },
      textarea,
      h('div', { class: 'composer-footer' }, modelBtn, h('span', { class: 'composer-spacer' }), sendBtn)
    );
    const composerWrap = h('div', { class: 'composer-wrap' }, composer, statusbar);

    textarea.addEventListener('input', () => {
      state.drafts[state.composerKey] = textarea.value;
      autoGrow(textarea);
      renderComposerState();
    });
    textarea.addEventListener('keydown', (e) => {
      if (e.key === 'Enter' && !e.shiftKey && !e.isComposing && e.keyCode !== 229) {
        e.preventDefault();
        sendMessage();
      }
    });

    const workspace = h('div', { class: 'workspace' }, topbar, scroll, composerWrap);
    const main = h('div', { class: 'main' }, workspace);
    const app = h('div', { class: 'app' }, sidebar, scrim, main);
    root.appendChild(app);

    Object.assign(state.el, {
      app, sidebar, sidebarList, searchInput, newThreadRow, themeBtn, main, topbar, scroll, content,
      textarea, modelBtn, modelLabel, sendBtn, statusbar,
      popoverRoot: document.getElementById('popover-root'),
      modalRoot: document.getElementById('modal-root'),
      toastRoot: document.getElementById('toast-root'),
    });
  }

  function toggleSidebarCollapse() {
    if (window.innerWidth <= 860) state.mobileSidebar = false;
    else state.sidebarCollapsed = true;
    renderAppClasses();
  }

  function toggleSidebarFromTopbar() {
    if (window.innerWidth <= 860) state.mobileSidebar = true;
    else state.sidebarCollapsed = false;
    renderAppClasses();
  }

  function renderAppClasses() {
    const app = state.el.app;
    if (!app) return;
    app.classList.toggle('sidebar-collapsed', state.sidebarCollapsed);
    app.classList.toggle('sidebar-mobile-open', state.mobileSidebar);
  }

  function autoGrow(ta) {
    ta.style.height = 'auto';
    ta.style.height = Math.min(ta.scrollHeight, 180) + 'px';
  }

  function isNearBottom() {
    const scroller = state.el.scroll;
    if (!scroller) return true;
    return scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight < 100;
  }

  function scrollToBottom() {
    requestAnimationFrame(() => {
      const scroller = state.el.scroll;
      if (scroller) scroller.scrollTop = scroller.scrollHeight;
    });
  }

  /* ---------- Routing ---------- */

  function parseHash() {
    const raw = location.hash.replace(/^#/, '');
    if (raw.startsWith('thread=')) {
      const id = decodeURIComponent(raw.slice(7));
      if (id) return { view: 'thread', id };
    }
    return { view: 'home' };
  }

  function navigate(hash) {
    if (location.hash === hash) applyRoute();
    else location.hash = hash;
  }

  async function applyRoute() {
    closePopover();
    const route = parseHash();
    if (route.view === 'thread') return openThread(route.id);
    return showHome();
  }

  function saveCurrentDraft() {
    if (!state.el.textarea) return;
    state.drafts[state.composerKey] = state.el.textarea.value;
  }

  function switchComposerKey(key) {
    const ta = state.el.textarea;
    saveCurrentDraft();
    state.composerKey = key;
    ta.value = state.drafts[key] || '';
    autoGrow(ta);
    renderComposerState();
  }

  function goNewThread(projectId) {
    if (projectId) state.homeProjectId = projectId;
    closePopover();
    state.mobileSidebar = false;
    renderAppClasses();
    const target = '#new';
    if (location.hash === target) applyRoute();
    else if (!location.hash) { try { history.replaceState(null, '', target); } catch (_) { location.hash = target; return; } applyRoute(); }
    else location.hash = target;
  }

  function openThreadById(id) {
    closePopover();
    state.mobileSidebar = false;
    renderAppClasses();
    if (state.currentThreadId === id && state.thread) { renderAll(); return; }
    navigate('#thread=' + encodeURIComponent(id));
  }

  /* ---------- Thread / home data flow ---------- */

  function closeEvents() {
    if (state.es) { try { state.es.close(); } catch (_) { /* ignore */ } state.es = null; }
  }

  function connectEvents(id) {
    closeEvents();
    if (typeof EventSource === 'undefined') return;
    state.esRetries = 0;
    openEventSource(id);
  }

  function openEventSource(id) {
    let es;
    try { es = new EventSource('/api/threads/' + encodeURIComponent(id) + '/events'); } catch (_) { return; }
    state.es = es;
    es.onopen = () => { if (state.es === es) state.esRetries = 0; };
    es.onmessage = (ev) => {
      if (state.es !== es || state.currentThreadId !== id) return;
      let data;
      try { data = JSON.parse(ev.data); } catch (_) { return; }
      handleEvent(data);
    };
    es.onerror = () => {
      if (state.es !== es) return;
      if (es.readyState === 2) {
        try { es.close(); } catch (_) { /* ignore */ }
        state.es = null;
        if (state.esRetries < 5 && state.currentThreadId === id) {
          state.esRetries += 1;
          setTimeout(() => {
            if (state.currentThreadId === id && !state.es) openEventSource(id);
          }, 1200 * state.esRetries);
        }
      }
    };
  }

  async function openThread(id) {
    if (state.currentThreadId === id && state.thread) { closePopover(); renderAll(); return; }
    const seq = ++state.routeSeq;
    closePopover();
    closeEvents();
    saveCurrentDraft();
    state.currentThreadId = id;
    state.thread = null;
    state.threadError = null;
    state.loadingThread = true;
    state.approvalBusy = false;
    state.autoScroll = true;
    state.openTools = new Set();
    state.modal = null;
    renderModal();
    renderAll();
    try {
      const view = await api('/api/threads/' + encodeURIComponent(id));
      if (seq !== state.routeSeq) return;
      state.loadingThread = false;
      state.thread = view;
      state.threadError = null;
      mergeSummary(summaryFromView(view));
      switchComposerKey('thread:' + id);
      connectEvents(id);
      renderAll();
      if (state.sidePane === 'review') loadDiff(true);
      else if (state.sidePane === 'terminal') renderSidePane();
    } catch (e) {
      if (seq !== state.routeSeq) return;
      state.loadingThread = false;
      if (e.status === 404) {
        closeEvents();
        state.currentThreadId = null;
        state.thread = null;
        state.threads = state.threads.filter((t) => t.id !== id);
        toast('Thread not found.', true);
        try { history.replaceState(null, '', '#new'); } catch (_) { /* ignore */ }
        showHome();
        return;
      }
      state.threadError = e.message;
      renderAll();
    }
  }

  function showHome() {
    state.routeSeq++;
    closePopover();
    closeEvents();
    if (state.currentThreadId || state.thread) saveCurrentDraft();
    state.currentThreadId = null;
    state.thread = null;
    state.threadError = null;
    state.loadingThread = false;
    state.approvalBusy = false;
    state.autoScroll = true;
    state.modal = null;
    renderModal();
    if (!projectById(state.homeProjectId)) {
      const fallback = defaultHomeProject();
      state.homeProjectId = fallback ? fallback.id : null;
    }
    switchComposerKey('new');
    renderAll();
    if (state.sidePane === 'review') { if (activeProject()) loadDiff(true); }
    else if (state.sidePane === 'terminal') renderSidePane();
    if (window.innerWidth > 860) {
      requestAnimationFrame(() => { try { state.el.textarea.focus({ preventScroll: true }); } catch (_) { /* ignore */ } });
    }
  }

  async function reloadActiveThread(id) {
    const seq = ++state.reloadSeq;
    try {
      const view = await api('/api/threads/' + encodeURIComponent(id));
      if (state.currentThreadId !== id || !state.thread || state.thread.id !== id) return;
      if (seq < state.appliedReloadSeq) return;
      state.appliedReloadSeq = seq;
      state.thread = view;
      mergeSummary(summaryFromView(view));
      renderSidebarList();
      renderTopbar();
      renderTranscript();
      renderComposerState();
      renderStatusbar();
    } catch (_) { /* ignore transient errors */ }
  }

  function scheduleActiveReload(id) {
    if (state.reloadTimer) clearTimeout(state.reloadTimer);
    state.reloadTimer = setTimeout(() => {
      state.reloadTimer = null;
      if (state.currentThreadId === id && state.thread) reloadActiveThread(id);
    }, 220);
  }

  function handleEvent(data) {
    const id = state.currentThreadId;
    if (!id || !data || !data.type) return;
    if (data.type === 'sync') { reloadActiveThread(id); return; }
    const thread = state.thread;
    if (!thread || thread.id !== id) return;

    if (data.type === 'delta') {
      const item = thread.items.find((i) => i.id === data.item_id);
      if (item && item.type === 'assistant') {
        item.text = (item.text || '') + (data.text || '');
        scheduleStreamUpdate(item.id);
      }
      return;
    }

    if (data.type === 'item') {
      const item = data.item;
      if (!item || !item.id) return;
      const idx = thread.items.findIndex((i) => i.id === item.id);
      if (idx >= 0) thread.items[idx] = item;
      else thread.items.push(item);
      if (item.type === 'tool' || item.type === 'changes') scheduleGitRefresh(thread.project_id);
      renderTranscript();
      return;
    }

    if (data.type === 'state') {
      const prevApproval = thread.pending_approval;
      const prevRunning = !!thread.running;
      thread.running = !!data.running;
      thread.pending_approval = data.pending_approval || null;
      if (data.title) thread.title = data.title;
      if (data.updated_at) thread.updated_at = data.updated_at;
      mergeSummary({
        id: thread.id, project_id: thread.project_id, title: thread.title, model: thread.model,
        permission_mode: thread.permission_mode, created_at: thread.created_at, updated_at: thread.updated_at,
        running: thread.running, pending_approval: thread.pending_approval,
      });
      if (thread.pending_approval && !prevApproval) state.autoScroll = true;
      state.approvalBusy = false;
      renderSidebarList();
      renderTopbar();
      renderComposerState();
      renderStatusbar();
      renderTranscript();
      if (prevRunning && !thread.running) scheduleGitRefresh(thread.project_id);
      if (!thread.running) scheduleActiveReload(id);
    }
  }

  function scheduleStreamUpdate(itemId) {
    state.pendingStream.add(itemId);
    if (state.streamRaf) return;
    state.streamRaf = requestAnimationFrame(() => {
      state.streamRaf = null;
      const ids = Array.from(state.pendingStream);
      state.pendingStream.clear();
      const thread = state.thread;
      if (!thread) return;
      let needFull = false;
      for (const id of ids) {
        const item = thread.items.find((i) => i.id === id);
        if (!item || item.type !== 'assistant') continue;
        const safe = window.CSS && CSS.escape ? CSS.escape(id) : id;
        const el = state.el.content.querySelector('[data-item-id="' + safe + '"] .md-body');
        if (!el) { needFull = true; continue; }
        el.innerHTML = renderMarkdown(item.text || '') + (item.streaming ? '<span class="stream-caret"></span>' : '');
        if ((item.text || '').trim()) {
          const working = state.el.content.querySelector('.working-row');
          if (working) working.remove();
        }
      }
      if (needFull) renderTranscript();
      else if (state.autoScroll) scrollToBottom();
    });
  }

  /* ---------- Sending ---------- */

  async function sendMessage() {
    const ta = state.el.textarea;
    if (state.thread && state.thread.running) { await stopThread(); return; }
    if (state.sending || state.loadingThread) return;
    // A thread that is still loading or failed to load cannot accept messages.
    if (state.currentThreadId && !state.thread) return;
    const text = ta.value.trim();
    if (!text) return;

    if (state.thread) {
      const id = state.thread.id;
      state.sending = true;
      renderComposerState();
      try {
        const view = await api('/api/threads/' + encodeURIComponent(id) + '/turns', {
          method: 'POST', body: { text, model: state.thread.model },
        });
        if (state.currentThreadId !== id || !state.thread) return;
        state.thread = view;
        delete state.drafts[state.composerKey];
        ta.value = '';
        autoGrow(ta);
        mergeSummary(summaryFromView(view));
        state.autoScroll = true;
        renderAll();
      } catch (e) {
        toast(e.message, true);
      } finally {
        state.sending = false;
        renderComposerState();
      }
      return;
    }

    const project = activeProject();
    if (!project) { openAddProject(); return; }
    state.sending = true;
    renderComposerState();
    try {
      const view = await api('/api/threads', {
        method: 'POST',
        body: { project_id: project.id, text, model: state.settings.model, permission_mode: state.settings.permission_mode || 'default' },
      });
      delete state.drafts['new'];
      state.composerKey = 'thread:' + view.id;
      ta.value = '';
      autoGrow(ta);
      state.sending = false;
      mergeSummary(summaryFromView(view));
      const proj = projectById(project.id);
      if (proj) proj.last_opened_at = Date.now();
      state.homeProjectId = project.id;
      state.currentThreadId = view.id;
      state.thread = view;
      state.loadingThread = false;
      state.threadError = null;
      state.autoScroll = true;
      connectEvents(view.id);
      navigate('#thread=' + encodeURIComponent(view.id));
      renderAll();
    } catch (e) {
      toast(e.message, true);
    } finally {
      state.sending = false;
      renderComposerState();
    }
  }

  async function stopThread() {
    const thread = state.thread;
    if (!thread || !thread.running) return;
    try {
      await api('/api/threads/' + encodeURIComponent(thread.id) + '/stop', { method: 'POST', body: {} });
    } catch (e) {
      toast(e.message, true);
    }
  }

  async function respondApproval(allow) {
    const thread = state.thread;
    if (!thread || !thread.pending_approval || state.approvalBusy) return;
    const approvalId = thread.pending_approval.id;
    state.approvalBusy = true;
    renderTranscript();
    try {
      await api('/api/threads/' + encodeURIComponent(thread.id) + '/approve', { method: 'POST', body: { approval_id: approvalId, allow } });
      setTimeout(() => {
        if (state.thread && state.thread.id === thread.id && state.approvalBusy) {
          state.approvalBusy = false;
          reloadActiveThread(thread.id);
        }
      }, 2500);
    } catch (e) {
      toast(e.message, true);
      if (state.thread && state.thread.id === thread.id) {
        state.approvalBusy = false;
        reloadActiveThread(thread.id);
      }
    }
  }

  async function setModel(model) {
    const value = String(model || '').trim();
    closePopover();
    if (!value) return;
    try {
      if (state.thread && state.currentThreadId) {
        const id = state.thread.id;
        const view = await api('/api/threads/' + encodeURIComponent(id), { method: 'PATCH', body: { model: value } });
        if (state.thread && state.thread.id === id) {
          state.thread.model = view.model;
          state.thread.updated_at = view.updated_at;
        }
        updateSummary(id, { model: view.model, updated_at: view.updated_at });
      } else {
        state.settings = await api('/api/settings', { method: 'PATCH', body: { model: value } });
      }
      renderComposerState();
      renderSidebarList();
      renderStatusbar();
      toast('Model set to ' + value);
    } catch (e) {
      toast(e.message, true);
    }
  }

  async function setPermission(mode) {
    closePopover();
    try {
      if (state.thread && state.currentThreadId) {
        const id = state.thread.id;
        const view = await api('/api/threads/' + encodeURIComponent(id), { method: 'PATCH', body: { permission_mode: mode } });
        if (state.thread && state.thread.id === id) state.thread.permission_mode = view.permission_mode;
        updateSummary(id, { permission_mode: view.permission_mode });
      } else {
        state.settings = await api('/api/settings', { method: 'PATCH', body: { permission_mode: mode } });
      }
      renderStatusbar();
      renderSidebarList();
      renderComposerState();
      toast(mode === 'full' ? 'Full access: commands and deletes run without asking' : 'Default permissions: commands and deletes ask first');
    } catch (e) {
      toast(e.message, true);
    }
  }

  function setHomeProject(id) {
    closePopover();
    state.homeProjectId = id;
    renderAll();
    if (state.sidePane === 'review') loadDiff(true);
    else if (state.sidePane === 'terminal') renderSidePane();
  }

  function useSuggestion(text) {
    const ta = state.el.textarea;
    ta.value = text;
    state.drafts[state.composerKey] = text;
    autoGrow(ta);
    renderComposerState();
    ta.focus();
    try { ta.setSelectionRange(text.length, text.length); } catch (_) { /* ignore */ }
  }

  /* ---------- Render: sidebar ---------- */

  function renderAppClassesSafe() {
    if (state.el.app) renderAppClasses();
  }

  function renderSidebarChrome() {
    if (!state.el.newThreadRow) return;
    state.el.newThreadRow.classList.toggle('selected', !state.currentThreadId && !state.thread);
    if (state.el.themeBtn) {
      const theme = state.settings && state.settings.theme === 'light' ? 'light' : 'dark';
      const next = theme === 'dark' ? 'light' : 'dark';
      state.el.themeBtn.replaceChildren(icon(theme === 'dark' ? 'sun' : 'moon'));
      state.el.themeBtn.title = 'Switch to ' + next + ' theme';
      state.el.themeBtn.setAttribute('aria-label', 'Switch to ' + next + ' theme');
    }
  }

  function threadRowEl(t, opts) {
    const options = opts || {};
    const selected = state.currentThreadId === t.id;
    const right = t.pending_approval
      ? h('span', { class: 'pill-approval', text: 'Needs approval' })
      : t.running
        ? h('span', { class: 'spinner' })
        : h('span', { class: 'nav-time', text: relativeTime(t.updated_at) });
    return button({
      class: 'thread-row' + (options.activeTask ? ' active-task-row' : '') + (selected ? ' selected' : ''),
      title: t.title || 'New thread',
      onclick: () => openThreadById(t.id),
    }, h('span', { class: 'thread-title', text: t.title || 'New thread' }), right);
  }

  function renderSidebarList() {
    const list = state.el.sidebarList;
    if (!list) return;
    list.replaceChildren();
    const filter = state.sidebarFilter.trim().toLowerCase();
    const active = state.threads.filter((t) => t.running || t.pending_approval);
    if (active.length && !filter) {
      list.append(h('div', { class: 'section-head' }, h('span', { class: 'section-title', text: 'Active tasks' })));
      const wrap = h('div', { class: 'active-tasks' });
      for (const t of active) wrap.append(threadRowEl(t, { activeTask: true }));
      list.append(wrap);
    }
    list.append(h('div', { class: 'section-head' }, h('span', { class: 'section-title', text: 'Threads' })));
    if (!state.projects.length) {
      list.append(h('div', { class: 'sidebar-empty', text: 'No projects yet. Add a folder to start a thread.' }));
    } else {
      const projects = [...state.projects].sort((a, b) => (b.last_opened_at || 0) - (a.last_opened_at || 0));
      let anyShown = false;
      for (const p of projects) {
        let threads = state.threads.filter((t) => t.project_id === p.id);
        if (filter) threads = threads.filter((t) => (t.title || '').toLowerCase().includes(filter));
        if (filter && !threads.length) continue;
        anyShown = true;
        threads.sort((a, b) => (b.updated_at || 0) - (a.updated_at || 0));
        const collapsed = filter ? false : !!state.collapsedProjects[p.id];
        const group = h('div', { class: 'project-group' });
        const toggle = button({
          class: 'project-toggle', title: p.path, 'aria-expanded': String(!collapsed),
          onclick: () => { state.collapsedProjects[p.id] = !state.collapsedProjects[p.id]; renderSidebarList(); },
        }, icon(collapsed ? 'chevron-right' : 'chevron-down'), icon('folder'), h('span', { class: 'project-name', text: p.name }));
        const tools = h('div', { class: 'project-tools' },
          button({ class: 'section-btn', title: 'New thread in ' + p.name, 'aria-label': 'New thread in ' + p.name, onclick: (e) => { e.stopPropagation(); goNewThread(p.id); } }, icon('plus')),
          button({ class: 'section-btn', title: 'Project actions', 'aria-label': 'Project actions', onclick: (e) => { e.stopPropagation(); openProjectMenu(e.currentTarget, p); } }, icon('more'))
        );
        group.append(h('div', { class: 'project-row' }, toggle, tools));
        if (!collapsed) {
          if (!threads.length) group.append(h('div', { class: 'thread-empty', text: 'No threads yet' }));
          else for (const t of threads) group.append(threadRowEl(t));
        }
        list.append(group);
      }
      if (filter && !anyShown) list.append(h('div', { class: 'sidebar-empty', text: 'No threads match your search.' }));
    }
    list.append(button({ class: 'nav-row add-project-row', onclick: openAddProject }, icon('plus'), h('span', { class: 'nav-title', text: 'Add project' })));
  }

  /* ---------- Render: topbar ---------- */

  function renderTopbar() {
    const bar = state.el.topbar;
    if (!bar) return;
    bar.replaceChildren();
    const left = h('div', { class: 'topbar-left' });
    left.append(button({ class: 'icon-btn expand-btn', title: 'Show sidebar', 'aria-label': 'Show sidebar', onclick: toggleSidebarFromTopbar }, icon('panel')));
    const title = state.thread ? state.thread.title : (state.currentThreadId ? 'Thread' : 'New thread');
    left.append(h('h1', { class: 'thread-heading', title, text: title }));
    const project = activeProject();
    if (project && state.thread) {
      left.append(h('span', { class: 'project-chip', title: project.path }, icon('folder'), h('span', { text: project.name })));
    }
    bar.append(left);

    const right = h('div', { class: 'topbar-right' });
    if (project) {
      const git = project.git || {};
      const reviewBtn = button({ class: 'pill-btn' + (state.sidePane === 'review' ? ' active' : ''), title: 'Review changes', onclick: () => togglePane('review') }, icon('diff'), h('span', { class: 'btn-label', text: 'Review' }));
      if (git.additions || git.deletions) {
        reviewBtn.append(h('span', { class: 'diff-counts' }, h('span', { class: 'add', text: '+' + git.additions }), h('span', { class: 'del', text: '−' + git.deletions })));
      }
      right.append(reviewBtn);
      right.append(button({ class: 'pill-btn' + (state.sidePane === 'terminal' ? ' active' : ''), title: 'Terminal', onclick: () => togglePane('terminal') }, icon('terminal'), h('span', { class: 'btn-label', text: 'Terminal' })));
      right.append(button({ class: 'pill-btn', title: 'Commit changes', onclick: openCommitModal }, icon('commit'), h('span', { class: 'btn-label', text: 'Commit' })));
      right.append(button({ class: 'pill-btn', title: 'Open project folder', onclick: () => openProjectFolder(project) }, icon('folder-open'), h('span', { class: 'btn-label', text: 'Open' })));
    }
    if (state.thread) {
      right.append(button({ class: 'icon-btn', title: 'Thread actions', 'aria-label': 'Thread actions', onclick: (e) => openThreadMenu(e.currentTarget) }, icon('more')));
    }
    bar.append(right);
  }

  /* ---------- Render: transcript ---------- */

  function formatApprovalDetail(req) {
    if (!req.detail) return '';
    return req.tool === 'delete_file' ? 'File: ' + req.detail : req.detail;
  }

  function buildApprovalCard(req) {
    const card = h('div', { class: 'approval-card' });
    card.append(h('div', { class: 'approval-head' }, icon('shield'), h('span', { text: req.summary || 'OpenCodex needs your approval' })));
    if (req.command) card.append(h('div', { class: 'approval-command', text: req.command }));
    if (req.detail) card.append(h('div', { class: 'approval-detail', text: formatApprovalDetail(req) }));
    card.append(h('div', { class: 'approval-actions' },
      button({ class: 'btn ghost sm', text: 'Deny', disabled: state.approvalBusy, onclick: () => respondApproval(false) }),
      button({ class: 'btn primary sm', text: state.approvalBusy ? 'Working…' : 'Approve', disabled: state.approvalBusy, onclick: () => respondApproval(true) })
    ));
    return card;
  }

  function renderToolEl(item) {
    const open = state.openTools.has(item.id);
    const wrap = h('div', { class: 'tool-item' + (open ? ' open' : ''), 'data-item-id': item.id });
    let statusCls = '';
    let statusHtml;
    if (item.status === 'running' || item.status === 'awaiting_approval') {
      statusCls = ' awaiting';
      statusHtml = h('span', { class: 'spinner' });
    } else if (item.status === 'done') {
      statusCls = ' done';
      statusHtml = icon('check');
    } else if (item.status === 'error') {
      statusCls = ' error';
      statusHtml = icon('x');
    } else if (item.status === 'denied') {
      statusCls = ' denied';
      statusHtml = icon('alert');
    } else {
      statusCls = ' denied';
      statusHtml = icon('stop');
    }
    const changes = item.changes || [];
    const add = changes.reduce((a, c) => a + (c.additions || 0), 0);
    const del = changes.reduce((a, c) => a + (c.deletions || 0), 0);
    const row = button({
      class: 'tool-row', 'aria-expanded': String(open), title: 'Show details',
      onclick: () => {
        if (state.openTools.has(item.id)) state.openTools.delete(item.id);
        else state.openTools.add(item.id);
        state.autoScroll = isNearBottom();
        renderTranscript();
      },
    },
      h('span', { class: 'tool-status' + statusCls }, statusHtml),
      h('span', { class: 'tool-title', text: item.title || item.name }),
      (add || del) ? h('span', { class: 'tool-stats' }, h('span', { class: 'add', text: '+' + add }), h('span', { class: 'del', text: '−' + del })) : null,
      h('span', { class: 'tool-right' },
        item.duration_ms !== null && item.duration_ms !== undefined ? h('span', { text: formatDuration(item.duration_ms) }) : null,
        icon('chevron-right', 'chevron')
      )
    );
    wrap.append(row);
    if (open) {
      let out = item.output;
      if (out === null || out === undefined || out === '') {
        if (item.status === 'awaiting_approval') out = 'Waiting for your approval.';
        else if (item.status === 'running') out = 'Running…';
        else out = '(no output)';
      }
      wrap.append(h('div', { class: 'tool-output', text: out }));
    }
    return wrap;
  }

  function renderChangesEl(item) {
    const files = item.files || [];
    const card = h('div', { class: 'changes-card', 'data-item-id': item.id });
    card.append(h('div', { class: 'changes-head' },
      h('span', { text: files.length + ' file' + (files.length === 1 ? '' : 's') + ' changed' }),
      h('span', { class: 'diff-stats' }, h('span', { class: 'add', text: '+' + (item.additions || 0) }), h('span', { class: 'del', text: '−' + (item.deletions || 0) }))
    ));
    for (const f of files) {
      card.append(button({ class: 'change-row', title: 'Review ' + f.path, onclick: () => openReview() },
        h('span', { class: 'change-path', text: f.path }),
        h('span', { class: 'change-stats' }, h('span', { class: 'add', text: '+' + f.additions }), h('span', { class: 'del', text: '−' + f.deletions }))
      ));
    }
    return card;
  }

  function renderItemEl(item) {
    if (!item) return null;
    if (item.type === 'user') {
      return h('div', { class: 'msg user', 'data-item-id': item.id },
        h('div', { class: 'bubble' }, h('div', { class: 'markdown md-body', html: renderMarkdown(item.text) }))
      );
    }
    if (item.type === 'assistant') {
      const wrap = h('div', { class: 'msg assistant', 'data-item-id': item.id });
      if (item.worked_ms !== null && item.worked_ms !== undefined && item.worked_ms >= 1500 && !item.streaming) {
        wrap.append(h('div', { class: 'worked-divider', text: 'Worked for ' + formatWorked(item.worked_ms) }));
      }
      const genericErrorText = item.text === "I couldn't complete this turn.";
      if ((item.text && !(item.error && genericErrorText)) || item.streaming) {
        wrap.append(h('div', { class: 'markdown md-body', html: renderMarkdown(item.text || '') + (item.streaming ? '<span class="stream-caret"></span>' : '') }));
      }
      if (item.error) {
        wrap.append(h('div', { class: 'error-card' },
          h('div', { class: 'error-title' }, icon('alert'), 'Something went wrong'),
          h('div', { class: 'error-detail', text: item.error })
        ));
      }
      if (!wrap.childNodes.length) return null;
      return wrap;
    }
    if (item.type === 'tool') return renderToolEl(item);
    if (item.type === 'changes') return renderChangesEl(item);
    return null;
  }

  function buildHome() {
    const project = activeProject();
    if (!state.projects.length) {
      return h('div', { class: 'empty-state' },
        h('div', { class: 'empty-icon' }, icon('folder-plus')),
        h('h2', { text: 'Add a project to get started' }),
        h('p', { text: 'OpenCodex is a private, local coding agent. Pick a folder on this computer, then ask it to build, fix, or explain code. Your files stay on your machine and go only to the model provider you choose.' }),
        button({ class: 'btn primary', onclick: openAddProject }, icon('plus'), 'Add project')
      );
    }
    const suggestions = ['Explain this codebase', 'Find and fix a bug', 'Write tests for this project', 'Add a README'];
    return h('div', { class: 'home-hero' },
      h('h1', { text: 'What should we build?' }),
      h('p', null, 'OpenCodex works inside ', h('strong', { text: project ? project.name : 'your project' }), ' on this computer. Ask it to write code, fix bugs, or run checks.'),
      h('div', { class: 'home-suggestions' }, suggestions.map((s) => button({ class: 'chip', text: s, onclick: () => useSuggestion(s) })))
    );
  }

  function renderTranscript() {
    const content = state.el.content;
    if (!content) return;
    content.className = 'thread-content';
    if (!state.thread) {
      content.replaceChildren();
      if (state.currentThreadId) {
        if (state.threadError) {
          content.append(h('div', { class: 'empty-state' },
            h('div', { class: 'empty-icon' }, icon('alert')),
            h('h2', { text: 'This thread could not be loaded' }),
            h('p', { text: state.threadError }),
            button({ class: 'btn primary', text: 'Back to new thread', onclick: () => goNewThread() })
          ));
        } else {
          content.append(h('div', { class: 'empty-state' }, h('span', { class: 'spinner' }), h('p', { text: 'Loading thread…' })));
        }
        return;
      }
      content.classList.add('home');
      content.replaceChildren(buildHome());
      return;
    }

    content.replaceChildren();
    const thread = state.thread;
    const items = thread.items || [];
    let approvalRendered = false;
    for (const item of items) {
      const el = renderItemEl(item);
      if (el) content.append(el);
      if (item.type === 'tool' && item.status === 'awaiting_approval' && thread.pending_approval && !approvalRendered) {
        content.append(buildApprovalCard(thread.pending_approval));
        approvalRendered = true;
      }
    }
    if (thread.pending_approval && !approvalRendered) content.append(buildApprovalCard(thread.pending_approval));
    if (thread.running && !thread.pending_approval) {
      const last = items[items.length - 1];
      const showWorking = last && (last.type === 'user' || (last.type === 'assistant' && last.streaming && !(last.text || '').trim()));
      if (showWorking) content.append(h('div', { class: 'working-row' }, h('span', { class: 'spinner' }), ' Working…'));
    }
    if (state.autoScroll) scrollToBottom();
  }

  /* ---------- Render: composer + status bar ---------- */

  function renderComposerState() {
    const ta = state.el.textarea;
    const sendBtn = state.el.sendBtn;
    if (!ta || !sendBtn) return;
    const running = !!(state.thread && state.thread.running);
    const loading = !!state.loadingThread;
    const failed = !!(state.currentThreadId && !state.thread && state.threadError);
    ta.disabled = loading || failed;
    if (loading) ta.placeholder = 'Loading thread…';
    else if (failed) ta.placeholder = 'Thread could not be loaded';
    else if (state.thread) ta.placeholder = 'Ask for follow-up changes';
    else if (activeProject()) ta.placeholder = 'Describe a task for ' + activeProject().name + '…';
    else ta.placeholder = 'Add a project to start…';

    if (state.el.modelLabel) state.el.modelLabel.textContent = currentModel();
    if (state.el.modelBtn) {
      state.el.modelBtn.disabled = loading || failed;
      state.el.modelBtn.title = 'Choose model (' + currentModel() + ')';
    }
    if (running) {
      sendBtn.replaceChildren(icon('stop'));
      sendBtn.title = 'Stop';
      sendBtn.setAttribute('aria-label', 'Stop');
      sendBtn.disabled = false;
    } else {
      sendBtn.replaceChildren(icon('arrow-up'));
      sendBtn.title = 'Send';
      sendBtn.setAttribute('aria-label', 'Send');
      sendBtn.disabled = loading || failed || state.sending || !ta.value.trim();
    }
  }

  function renderStatusbar() {
    const bar = state.el.statusbar;
    if (!bar) return;
    bar.replaceChildren();
    bar.append(h('span', { class: 'status-chip static', title: 'OpenCodex runs on this computer. Your code stays local.' }, icon('laptop'), h('span', { class: 'chip-label', text: 'Local' })));
    const perm = currentPermission();
    bar.append(button({
      class: 'status-chip', title: 'Change permissions for this ' + (state.thread ? 'thread' : 'workspace'),
      onclick: (e) => openPermissionsPopover(e.currentTarget),
    }, icon('shield'), h('span', { class: 'chip-label', text: perm === 'full' ? 'Full access' : 'Default permissions' }), icon('chevron-down', 'chevron')));
    if (!state.thread && !state.currentThreadId) {
      const project = activeProject();
      bar.append(button({
        class: 'status-chip', title: 'Choose project',
        onclick: (e) => openProjectsPopover(e.currentTarget),
      }, icon('folder'), h('span', { class: 'chip-label', text: project ? project.name : 'Choose project' }), icon('chevron-down', 'chevron')));
    }
    bar.append(h('div', { class: 'status-spacer' }));
    const project = activeProject();
    if (project) {
      const git = project.git || {};
      const label = git.is_repo ? (git.branch || 'no commits yet') : 'No git repo';
      bar.append(h('span', { class: 'branch-chip', title: git.is_repo ? 'Current Git branch' : 'This folder is not tracked with Git' }, icon('branch'), h('span', { text: label })));
    }
  }

  function renderAll() {
    if (!state.el.app) return;
    renderAppClassesSafe();
    renderSidebarChrome();
    renderSidebarList();
    renderTopbar();
    renderTranscript();
    renderComposerState();
    renderStatusbar();
    renderSidePane();
  }

  /* ---------- Popovers ---------- */

  function placePopover(el, anchor, align) {
    const r = anchor.getBoundingClientRect();
    const pw = el.offsetWidth;
    const ph = el.offsetHeight;
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    let left = align === 'right' ? r.right - pw : r.left;
    left = Math.max(8, Math.min(left, vw - pw - 8));
    let top = r.bottom + 6;
    if (top + ph > vh - 8) {
      const above = r.top - ph - 6;
      top = above >= 8 ? above : Math.max(8, vh - ph - 8);
    }
    el.style.left = left + 'px';
    el.style.top = top + 'px';
  }

  function openPopover(spec) {
    state.popover = Object.assign({ align: 'left' }, spec);
    renderPopover();
  }

  function closePopover() {
    if (!state.popover) return;
    state.popover = null;
    if (state.el.popoverRoot) state.el.popoverRoot.replaceChildren();
  }

  function modelItemEl(id, sub, current) {
    const right = id === current ? icon('check', 'check') : (sub ? h('span', { class: 'popover-hint', text: sub }) : null);
    return button({ class: 'popover-item' + (id === current ? ' selected' : ''), title: id, onclick: () => setModel(id) },
      h('span', { class: 'popover-label', text: id }), right);
  }

  async function loadModels() {
    state.modelsLoading = true;
    state.modelsError = null;
    renderPopover();
    try {
      const res = await api('/api/models');
      state.models = (res && res.models ? res.models : []).map((m) => ({ id: m.id, owned_by: m.owned_by || '' }));
      state.modelsError = null;
    } catch (e) {
      state.models = null;
      state.modelsError = e.message;
    } finally {
      state.modelsLoading = false;
      if (state.popover && state.popover.type === 'model') renderPopover();
    }
  }

  function openModelPopover(anchor) {
    if (state.popover && state.popover.type === 'model' && state.popover.anchor === anchor) { closePopover(); return; }
    state.modelFilter = '';
    const needFetch = !state.models && !state.modelsLoading;
    state.modelsLoading = needFetch ? true : state.modelsLoading;
    if (needFetch) state.modelsError = null;
    openPopover({ type: 'model', anchor, align: 'left' });
    if (needFetch) loadModels();
  }

  function openPermissionsPopover(anchor) {
    if (state.popover && state.popover.type === 'permissions') { closePopover(); return; }
    openPopover({ type: 'permissions', anchor, align: 'left' });
  }

  function openProjectsPopover(anchor) {
    if (state.popover && state.popover.type === 'projects') { closePopover(); return; }
    openPopover({ type: 'projects', anchor, align: 'left' });
  }

  function openThreadMenu(anchor) {
    if (state.popover && state.popover.type === 'thread-menu') { closePopover(); return; }
    openPopover({ type: 'thread-menu', anchor, align: 'right' });
  }

  function openProjectMenu(anchor, project) {
    closePopover();
    openPopover({ type: 'project-menu', anchor, align: 'left', projectId: project.id });
  }

  function renderPopover() {
    const root = state.el.popoverRoot;
    if (!root) return;
    root.replaceChildren();
    const pop = state.popover;
    if (!pop) return;
    const anchor = pop.anchor;
    if (!anchor || !anchor.isConnected) { state.popover = null; return; }
    const el = h('div', { class: 'popover' + (pop.type === 'model' ? ' model-popover' : ''), role: 'menu' });
    root.append(el);

    if (pop.type === 'model') {
      const search = h('input', { type: 'text', placeholder: 'Search models…', value: state.modelFilter || '', spellcheck: false, autocomplete: 'off', 'aria-label': 'Search models' });
      const listEl = h('div', { class: 'popover-list' });
      const fill = () => {
        listEl.replaceChildren();
        const current = currentModel();
        const q = (state.modelFilter || '').trim().toLowerCase();
        const models = (state.models || []).filter((m) => !q || m.id.toLowerCase().includes(q) || (m.owned_by || '').toLowerCase().includes(q));
        if (state.modelsLoading) {
          listEl.append(h('div', { class: 'popover-empty' }, h('span', { class: 'spinner' }), ' Loading models…'));
          return;
        }
        for (const m of models) listEl.append(modelItemEl(m.id, m.owned_by, current));
        const typed = (state.modelFilter || '').trim();
        if (typed && !(state.models || []).some((m) => m.id === typed)) listEl.append(modelItemEl(typed, 'Custom', current));
        if (!models.length && !typed) listEl.append(h('div', { class: 'popover-empty', text: state.modelsError ? 'Models could not be loaded.' : 'No models found.' }));
      };
      search.addEventListener('input', () => { state.modelFilter = search.value; fill(); });
      el.append(h('div', { class: 'popover-search' }, search), listEl);
      el.append(h('div', { class: 'popover-note', text: state.modelsError ? state.modelsError : 'Type a name to use a custom model. Models load from your provider.' }));
      fill();
      if (anchor.isConnected) placePopover(el, anchor, pop.align);
      requestAnimationFrame(() => { try { search.focus(); } catch (_) { /* ignore */ } });
      return;
    }

    if (pop.type === 'permissions') {
      const current = currentPermission();
      const options = [
        ['default', 'Default permissions', 'Ask first', 'shield'],
        ['full', 'Full access', 'No prompts', 'sparkles'],
      ];
      for (const [mode, label, hint, ico] of options) {
        el.append(button({ class: 'popover-item' + (mode === current ? ' selected' : ''), onclick: () => setPermission(mode) },
          icon(ico), h('span', { class: 'popover-label', text: label }),
          mode === current ? icon('check', 'check') : h('span', { class: 'popover-hint', text: hint })));
      }
      el.append(h('div', { class: 'popover-note', text: 'Default asks before commands and file deletes. File edits inside the project run freely.' }));
    } else if (pop.type === 'projects') {
      const current = activeProject();
      const projects = [...state.projects].sort((a, b) => (b.last_opened_at || 0) - (a.last_opened_at || 0));
      for (const p of projects) {
        el.append(button({ class: 'popover-item' + (current && current.id === p.id ? ' selected' : ''), title: p.path, onclick: () => setHomeProject(p.id) },
          icon('folder'), h('span', { class: 'popover-label', text: p.name }),
          current && current.id === p.id ? icon('check', 'check') : null));
      }
      if (projects.length) el.append(h('div', { class: 'popover-sep' }));
      el.append(button({ class: 'popover-item', onclick: () => { closePopover(); openAddProject(); } }, icon('folder-plus'), h('span', { class: 'popover-label', text: 'Add project…' })));
    } else if (pop.type === 'thread-menu') {
      const t = state.thread;
      if (t) {
        el.append(button({ class: 'popover-item', onclick: () => { closePopover(); openRenameThread(); } }, icon('edit'), h('span', { class: 'popover-label', text: 'Rename thread' })));
        el.append(h('div', { class: 'popover-sep' }));
        el.append(button({ class: 'popover-item danger', onclick: () => { closePopover(); confirmDeleteThread(t); } }, icon('trash'), h('span', { class: 'popover-label', text: 'Delete thread' })));
      }
    } else if (pop.type === 'project-menu') {
      const project = projectById(pop.projectId);
      if (project) {
        el.append(button({ class: 'popover-item', onclick: () => { closePopover(); goNewThread(project.id); } }, icon('plus'), h('span', { class: 'popover-label', text: 'New thread' })));
        el.append(button({ class: 'popover-item', onclick: () => { closePopover(); openProjectFolder(project); } }, icon('folder-open'), h('span', { class: 'popover-label', text: 'Open folder' })));
        el.append(button({ class: 'popover-item', onclick: async () => { closePopover(); const ok = await copyText(project.path); toast(ok ? 'Path copied' : 'Could not copy path', !ok); } }, icon('copy'), h('span', { class: 'popover-label', text: 'Copy path' })));
        el.append(h('div', { class: 'popover-sep' }));
        el.append(button({ class: 'popover-item danger', onclick: () => { closePopover(); confirmRemoveProject(project); } }, icon('trash'), h('span', { class: 'popover-label', text: 'Remove project' })));
      }
    }
    placePopover(el, anchor, pop.align);
  }

  /* ---------- Modals ---------- */

  function openModal(modal) {
    state.modal = modal;
    renderModal();
  }

  function closeModal(force) {
    if (state.modal && state.modal.busy && !force) return;
    state.modal = null;
    renderModal();
  }

  function renderModal() {
    const root = state.el.modalRoot;
    if (!root) return;
    root.replaceChildren();
    const m = state.modal;
    if (!m) return;
    const overlay = h('div', { class: 'modal-overlay', onmousedown: (e) => { if (e.target === overlay && !m.busy) closeModal(); } });
    let modalEl = null;
    if (m.type === 'add-project') modalEl = buildAddProjectModal(m);
    else if (m.type === 'settings') modalEl = buildSettingsModal(m);
    else if (m.type === 'commit') modalEl = buildCommitModal(m);
    else if (m.type === 'rename') modalEl = buildRenameModal(m);
    else if (m.type === 'confirm') modalEl = buildConfirmModal(m);
    if (!modalEl) { state.modal = null; return; }
    overlay.append(modalEl);
    root.append(overlay);
    requestAnimationFrame(() => {
      const target = modalEl.querySelector('[data-autofocus]');
      if (target) {
        try { target.focus(); if (target.tagName === 'INPUT') target.select(); } catch (_) { /* ignore */ }
      }
    });
  }

  /* --- Add project --- */

  function openAddProject() {
    closePopover();
    const modal = { type: 'add-project', busy: false, error: null, loading: true, fs: null, fsError: null, pathInput: '' };
    openModal(modal);
    loadFs(state.lastFsPath || '');
  }

  async function loadFs(pathInput) {
    const m = state.modal;
    if (!m || m.type !== 'add-project') return;
    m.loading = true;
    m.fsError = null;
    m.error = null;
    renderModal();
    try {
      const trimmed = String(pathInput || '').trim();
      const query = trimmed && trimmed !== '~' ? '?path=' + encodeURIComponent(trimmed) : '';
      const data = await api('/api/fs' + query);
      if (state.modal !== m) return;
      m.fs = data;
      m.loading = false;
      m.fsError = null;
      m.pathInput = data.path;
      state.lastFsPath = data.path;
      renderModal();
    } catch (e) {
      if (state.modal !== m) return;
      m.loading = false;
      m.fs = null;
      m.fsError = e.message;
      renderModal();
    }
  }

  function buildAddProjectModal(m) {
    const modal = h('div', { class: 'modal' });
    modal.append(h('h2', { text: 'Add project' }), h('p', { class: 'modal-sub', text: 'Choose a folder on this computer. OpenCodex reads and edits files only inside that folder.' }));
    const pathInput = h('input', { type: 'text', value: m.pathInput || '', placeholder: '/path/to/project', spellcheck: false, autocomplete: 'off', 'aria-label': 'Folder path' });
    pathInput.addEventListener('input', () => { m.pathInput = pathInput.value; });
    const go = () => { m.error = null; loadFs(m.pathInput); };
    pathInput.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); go(); } });
    modal.append(h('div', { class: 'field' },
      h('label', { text: 'Folder path' }),
      h('div', { class: 'fs-path-row' }, pathInput, button({ class: 'btn ghost', text: 'Go', disabled: m.busy, onclick: go }))
    ));
    if (m.error) modal.append(h('div', { class: 'modal-error', text: m.error }));
    const list = h('div', { class: 'fs-list' });
    if (m.loading) {
      list.append(h('div', { class: 'fs-empty' }, h('span', { class: 'spinner' }), ' Reading folder…'));
    } else if (m.fs) {
      if (m.fs.parent) {
        list.append(button({ class: 'fs-row', onclick: () => { m.error = null; loadFs(m.fs.parent); } }, icon('arrow-left'), h('span', { text: '..' })));
      }
      for (const dir of m.fs.dirs || []) {
        list.append(button({ class: 'fs-row', onclick: () => { if (state.modal === m) { m.error = null; loadFs(dir.path); } } }, icon('folder'), h('span', { text: dir.name })));
      }
      if (!(m.fs.dirs || []).length) {
        list.append(h('div', { class: 'fs-empty', text: m.fs.parent ? 'No subfolders here. Use this folder as your project.' : 'This folder has no subfolders.' }));
      }
    } else {
      list.append(h('div', { class: 'fs-empty', text: m.fsError || 'Could not read this folder.' }));
    }
    modal.append(list);
    const current = m.fs ? m.fs.path : '';
    modal.append(h('div', { class: 'modal-footer' },
      button({ class: 'btn ghost', text: 'Cancel', disabled: m.busy, onclick: () => closeModal() }),
      button({ class: 'btn primary', text: m.busy ? 'Adding…' : 'Use this folder', disabled: m.busy || !current, onclick: () => addProjectPath(current) })
    ));
    return modal;
  }

  async function addProjectPath(path) {
    const m = state.modal;
    if (!m || m.type !== 'add-project' || m.busy) return;
    m.busy = true;
    m.error = null;
    renderModal();
    try {
      const view = await api('/api/projects', { method: 'POST', body: { path } });
      const existed = state.projects.some((p) => p.id === view.id);
      if (existed) {
        const i = state.projects.findIndex((p) => p.id === view.id);
        state.projects[i] = view;
      } else state.projects.push(view);
      if (state.modal !== m) return;
      closeModal(true);
      if (!state.thread && !state.currentThreadId) {
        state.homeProjectId = view.id;
        renderAll();
        if (window.innerWidth > 860) { try { state.el.textarea.focus({ preventScroll: true }); } catch (_) { /* ignore */ } }
      } else {
        renderSidebarList();
        renderTopbar();
        renderStatusbar();
      }
      toast(existed ? 'Project "' + view.name + '" is ready' : 'Project "' + view.name + '" added');
      if (state.sidePane === 'review') loadDiff(true);
      else if (state.sidePane === 'terminal') renderSidePane();
    } catch (e) {
      if (state.modal === m) {
        m.busy = false;
        m.error = e.message;
        renderModal();
      } else toast(e.message, true);
    }
  }

  /* --- Settings --- */

  function openSettings() {
    closePopover();
    const s = state.settings || {};
    openModal({
      type: 'settings', busy: false, error: null,
      values: {
        provider_base_url: s.provider_base_url || '', api_key: '', model: s.model || '',
        permission_mode: s.permission_mode || 'default', theme: s.theme || 'dark',
        has_api_key: !!s.has_api_key,
      },
    });
  }

  function buildSettingsModal(m) {
    const v = m.values;
    const modal = h('div', { class: 'modal' });
    modal.append(h('h2', { text: 'Settings' }), h('p', { class: 'modal-sub', text: 'Choose your model provider, default permissions, and appearance. Settings stay on this computer.' }));

    const bind = (key, el) => {
      const sync = () => { v[key] = el.value; };
      el.addEventListener('input', sync);
      el.addEventListener('change', sync);
      return el;
    };

    const provider = h('div', { class: 'modal-section' }, h('div', { class: 'modal-section-title', text: 'Model provider' }));
    const urlInput = bind('provider_base_url', h('input', { type: 'text', value: v.provider_base_url, placeholder: 'https://api.example.com/v1', spellcheck: false, autocomplete: 'off', 'data-autofocus': '' }));
    provider.append(h('div', { class: 'field' }, h('label', { text: 'Base URL' }), urlInput,
      h('div', { class: 'form-hint', text: 'Any OpenAI-compatible API root. The default is a free gateway that needs no API key.' })));
    const keyInput = bind('api_key', h('input', { type: 'password', value: v.api_key, placeholder: v.has_api_key ? 'A key is saved. Leave blank to keep it.' : 'Optional API key', autocomplete: 'new-password' }));
    const keyField = h('div', { class: 'field' }, h('label', { text: 'API key' }), keyInput,
      h('div', { class: 'form-hint', text: 'Stored in settings.json in your OpenCodex data folder with owner-only permissions. It is never shown again in this app.' }));
    if (v.has_api_key) {
      keyField.append(button({
        class: 'link-danger', text: 'Remove saved API key',
        onclick: async () => {
          try {
            const s = await api('/api/settings', { method: 'PATCH', body: { provider_api_key: '' } });
            state.settings = s;
            v.has_api_key = false;
            v.api_key = '';
            if (state.modal === m) renderModal();
            toast('API key removed');
          } catch (e) { m.error = e.message; if (state.modal === m) renderModal(); }
        },
      }));
    }
    provider.append(keyField);
    const modelInput = bind('model', h('input', { type: 'text', value: v.model, placeholder: 'nitrogen-auto', spellcheck: false, autocomplete: 'off' }));
    provider.append(h('div', { class: 'field' }, h('label', { text: 'Default model' }), modelInput,
      h('div', { class: 'form-hint', text: 'Used for new threads. You can switch models anytime from the composer.' })));
    modal.append(provider);

    const perms = h('div', { class: 'modal-section' }, h('div', { class: 'modal-section-title', text: 'Permissions' }));
    const permSelect = bind('permission_mode', h('select', null,
      h('option', { value: 'default', text: 'Default permissions — ask before commands and deletes' }),
      h('option', { value: 'full', text: 'Full access — run commands and deletes without asking' })
    ));
    permSelect.value = v.permission_mode;
    perms.append(h('div', { class: 'field' }, h('label', { text: 'Default mode for new threads' }), permSelect,
      h('div', { class: 'form-hint', text: 'File edits inside the project always run without a prompt. Commands and file deletes can ask for approval in Default mode.' })));
    modal.append(perms);

    const appearance = h('div', { class: 'modal-section' }, h('div', { class: 'modal-section-title', text: 'Appearance' }));
    const themeSelect = bind('theme', h('select', null, h('option', { value: 'dark', text: 'Dark' }), h('option', { value: 'light', text: 'Light' })));
    themeSelect.value = v.theme;
    appearance.append(h('div', { class: 'field' }, h('label', { text: 'Theme' }), themeSelect));
    modal.append(appearance);

    const about = h('div', { class: 'modal-section' }, h('div', { class: 'modal-section-title', text: 'About' }));
    about.append(h('div', { class: 'field' }, h('label', { text: 'Data folder' }), h('div', { class: 'data-path', text: state.dataDir }),
      h('div', { class: 'form-hint', text: 'OpenCodex ' + state.version + ' · Local server on 127.0.0.1 · Settings, projects, and threads live in this folder.' })));
    modal.append(about);

    if (m.error) modal.append(h('div', { class: 'modal-error', text: m.error }));
    modal.append(h('div', { class: 'modal-footer' },
      button({ class: 'btn ghost', text: 'Cancel', disabled: m.busy, onclick: () => closeModal() }),
      button({ class: 'btn primary', text: m.busy ? 'Saving…' : 'Save settings', disabled: m.busy, onclick: () => saveSettings(m) })
    ));
    return modal;
  }

  async function saveSettings(m) {
    if (m.busy) return;
    const v = m.values;
    m.busy = true;
    m.error = null;
    renderModal();
    const body = { provider_base_url: v.provider_base_url, model: v.model, permission_mode: v.permission_mode, theme: v.theme };
    const key = String(v.api_key || '').trim();
    if (key) body.provider_api_key = key;
    try {
      const s = await api('/api/settings', { method: 'PATCH', body });
      state.settings = s;
      state.models = null;
      state.modelsError = null;
      applyTheme();
      if (state.modal === m) closeModal(true);
      renderAll();
      toast('Settings saved');
    } catch (e) {
      m.busy = false;
      m.error = e.message;
      if (state.modal === m) renderModal();
    }
  }

  /* --- Commit --- */

  function openCommitModal() {
    const project = activeProject();
    if (!project) { toast('Add a project first.', true); return; }
    closePopover();
    if (!project.git || !project.git.is_repo) {
      openConfirm({
        title: 'Initialize Git repository?',
        body: project.name + ' is not a Git repository yet. Initialize one so you can review changes and make commits.',
        confirmLabel: 'Initialize repository',
        onConfirm: () => initializeGit(project.id),
      });
      return;
    }
    openModal({
      type: 'commit', projectId: project.id, busy: false, error: null,
      values: { message: state.lastCommitMessage || '', stage_all: (project.git.files_changed || 0) > 0 },
    });
  }

  function buildCommitModal(m) {
    const project = projectById(m.projectId);
    const modal = h('div', { class: 'modal modal-sm' });
    if (!project) { modal.append(h('h2', { text: 'Project not found' })); return modal; }
    const v = m.values;
    const git = project.git || {};
    modal.append(h('h2', { text: 'Commit changes' }), h('p', { class: 'modal-sub', text: 'Commit staged changes in ' + project.name + ' (' + (git.branch || 'current branch') + ').' }));
    const message = h('textarea', { placeholder: 'Describe what changed and why', spellcheck: true, 'data-autofocus': '' });
    message.value = v.message;
    const commitBtn = button({ class: 'btn primary', text: m.busy ? 'Committing…' : 'Commit', disabled: m.busy || !String(v.message || '').trim(), onclick: () => submitCommit(m) });
    message.addEventListener('input', () => { v.message = message.value; commitBtn.disabled = m.busy || !message.value.trim(); });
    modal.append(h('div', { class: 'field' }, h('label', { text: 'Commit message' }), message,
      h('div', { class: 'form-hint', text: (git.files_changed || 0) + ' unstaged file' + (git.files_changed === 1 ? '' : 's') + ' (+' + (git.additions || 0) + ' −' + (git.deletions || 0) + ').' })));
    const checkbox = h('input', { type: 'checkbox' });
    checkbox.checked = !!v.stage_all;
    checkbox.addEventListener('change', () => { v.stage_all = checkbox.checked; });
    modal.append(h('label', { class: 'checkbox-row' }, checkbox, h('span', { text: 'Stage all changes before committing' })));
    if (m.error) modal.append(h('div', { class: 'modal-error', text: m.error }));
    modal.append(h('div', { class: 'modal-footer' },
      button({ class: 'btn ghost', text: 'Cancel', disabled: m.busy, onclick: () => closeModal() }),
      commitBtn
    ));
    return modal;
  }

  async function submitCommit(m) {
    if (m.busy) return;
    const v = m.values;
    if (!String(v.message || '').trim()) return;
    m.busy = true;
    m.error = null;
    renderModal();
    try {
      const res = await api('/api/projects/' + encodeURIComponent(m.projectId) + '/git/commit', {
        method: 'POST', body: { message: v.message, stage_all: !!v.stage_all },
      });
      state.lastCommitMessage = '';
      if (state.modal === m) closeModal(true);
      toast(res && res.hash ? 'Committed ' + res.hash : 'Changes committed');
      await refreshGitSummary(m.projectId);
      if (state.sidePane === 'review') loadDiff(true);
    } catch (e) {
      m.busy = false;
      m.error = e.message;
      if (state.modal === m) renderModal();
    }
  }

  /* --- Rename --- */

  function openRenameThread() {
    const t = state.thread;
    if (!t) return;
    openModal({ type: 'rename', threadId: t.id, busy: false, error: null, values: { title: t.title || '' } });
  }

  function buildRenameModal(m) {
    const modal = h('div', { class: 'modal modal-sm' });
    modal.append(h('h2', { text: 'Rename thread' }), h('p', { class: 'modal-sub', text: 'Give this thread a short, clear name.' }));
    const input = h('input', { type: 'text', value: m.values.title, maxlength: '80', spellcheck: false, autocomplete: 'off', 'data-autofocus': '' });
    const saveBtn = button({ class: 'btn primary', text: m.busy ? 'Saving…' : 'Rename', disabled: m.busy || !String(m.values.title || '').trim(), onclick: () => submitRename(m) });
    input.addEventListener('input', () => { m.values.title = input.value; saveBtn.disabled = m.busy || !input.value.trim(); });
    input.addEventListener('keydown', (e) => { if (e.key === 'Enter') { e.preventDefault(); submitRename(m); } });
    modal.append(h('div', { class: 'field' }, h('label', { text: 'Title' }), input));
    if (m.error) modal.append(h('div', { class: 'modal-error', text: m.error }));
    modal.append(h('div', { class: 'modal-footer' },
      button({ class: 'btn ghost', text: 'Cancel', disabled: m.busy, onclick: () => closeModal() }),
      saveBtn
    ));
    return modal;
  }

  async function submitRename(m) {
    if (m.busy) return;
    const title = String(m.values.title || '').trim();
    if (!title) return;
    m.busy = true;
    m.error = null;
    renderModal();
    try {
      const view = await api('/api/threads/' + encodeURIComponent(m.threadId), { method: 'PATCH', body: { title } });
      if (state.thread && state.thread.id === view.id) {
        state.thread.title = view.title;
        state.thread.updated_at = view.updated_at;
      }
      updateSummary(view.id, { title: view.title, updated_at: view.updated_at });
      if (state.modal === m) closeModal(true);
      renderTopbar();
      renderSidebarList();
      renderTranscript();
      toast('Thread renamed');
    } catch (e) {
      m.busy = false;
      m.error = e.message;
      if (state.modal === m) renderModal();
    }
  }

  /* --- Confirm --- */

  function openConfirm(spec) {
    openModal({
      type: 'confirm', title: spec.title, body: spec.body, confirmLabel: spec.confirmLabel || 'Confirm',
      danger: !!spec.danger, onConfirm: spec.onConfirm, busy: false, error: null,
    });
  }

  function buildConfirmModal(m) {
    const modal = h('div', { class: 'modal modal-sm' });
    modal.append(h('h2', { text: m.title }), h('p', { class: 'modal-sub', text: m.body }));
    if (m.error) modal.append(h('div', { class: 'modal-error', text: m.error }));
    modal.append(h('div', { class: 'modal-footer' },
      button({ class: 'btn ghost', text: 'Cancel', disabled: m.busy, onclick: () => closeModal() }),
      button({
        class: 'btn ' + (m.danger ? 'danger' : 'primary'), text: m.busy ? 'Working…' : m.confirmLabel, disabled: m.busy, 'data-autofocus': '',
        onclick: async () => {
          if (m.busy) return;
          m.busy = true;
          m.error = null;
          renderModal();
          try {
            await m.onConfirm();
            if (state.modal === m) closeModal(true);
          } catch (e) {
            m.busy = false;
            m.error = e.message;
            if (state.modal === m) renderModal();
          }
        },
      })
    ));
    return modal;
  }

  function confirmDeleteThread(t) {
    openConfirm({
      title: 'Delete thread?',
      body: '"' + (t.title || 'New thread') + '" will be removed from your history. Files in your project are not changed.',
      confirmLabel: 'Delete thread', danger: true,
      onConfirm: async () => {
        await api('/api/threads/' + encodeURIComponent(t.id), { method: 'DELETE' });
        state.threads = state.threads.filter((x) => x.id !== t.id);
        if (state.currentThreadId === t.id) {
          closeEvents();
          state.currentThreadId = null;
          state.thread = null;
          state.modal = null;
          renderModal();
          if (!projectById(state.homeProjectId)) {
            const fallback = defaultHomeProject();
            state.homeProjectId = fallback ? fallback.id : null;
          }
          navigate('#new');
        } else {
          renderSidebarList();
        }
        toast('Thread deleted');
      },
    });
  }

  function confirmRemoveProject(project) {
    const count = state.threads.filter((t) => t.project_id === project.id).length;
    openConfirm({
      title: 'Remove project?',
      body: project.name + ' will be removed from OpenCodex' + (count ? ' along with ' + count + ' thread' + (count === 1 ? '' : 's') : '') + '. Files on disk are not touched.',
      confirmLabel: 'Remove project', danger: true,
      onConfirm: async () => {
        await api('/api/projects/' + encodeURIComponent(project.id), { method: 'DELETE' });
        state.projects = state.projects.filter((p) => p.id !== project.id);
        state.threads = state.threads.filter((t) => t.project_id !== project.id);
        const fallback = defaultHomeProject();
        if (state.homeProjectId === project.id) state.homeProjectId = fallback ? fallback.id : null;
        const wasActive = !!(state.thread && state.thread.project_id === project.id);
        if (wasActive) {
          closeEvents();
          state.currentThreadId = null;
          state.thread = null;
          state.modal = null;
          renderModal();
          if (!projectById(state.homeProjectId)) state.homeProjectId = fallback ? fallback.id : null;
          navigate('#new');
        } else {
          renderAll();
          if (state.sidePane === 'review') { if (activeProject()) loadDiff(true); else renderSidePane(); }
          else if (state.sidePane === 'terminal') renderSidePane();
        }
        toast('Project removed');
      },
    });
  }

  function confirmRevertFile(project, file) {
    openConfirm({
      title: file.untracked ? 'Delete untracked file?' : 'Revert changes?',
      body: file.untracked
        ? 'Delete ' + file.path + '? It is not tracked by Git, so it cannot be restored.'
        : 'Discard the unstaged changes in ' + file.path + '? This cannot be undone.',
      confirmLabel: file.untracked ? 'Delete file' : 'Revert', danger: true,
      onConfirm: async () => {
        const res = await api('/api/projects/' + encodeURIComponent(project.id) + '/git/revert', { method: 'POST', body: { file: file.path } });
        await refreshGitSummary(project.id);
        await loadDiff(true);
        if (res && res.message) toast(res.message);
      },
    });
  }

  /* ---------- Git + panes ---------- */

  function togglePane(kind) {
    const project = activeProject();
    if (!project) { toast('Add a project first.', true); return; }
    if (state.sidePane === kind) { state.sidePane = null; renderTopbar(); renderSidePane(); return; }
    state.sidePane = kind;
    if (kind === 'terminal') state.terminalFocus = true;
    renderTopbar();
    if (kind === 'review') loadDiff(true);
    else renderSidePane();
  }

  function closeSidePane() {
    state.sidePane = null;
    renderTopbar();
    renderSidePane();
  }

  function openReview() {
    if (state.sidePane === 'review') loadDiff(true);
    else togglePane('review');
  }

  async function openProjectFolder(project) {
    try { await api('/api/projects/' + encodeURIComponent(project.id) + '/open', { method: 'POST', body: {} }); }
    catch (e) { toast(e.message, true); }
  }

  function scheduleGitRefresh(projectId) {
    if (!projectId) return;
    if (state.gitTimers[projectId]) clearTimeout(state.gitTimers[projectId]);
    state.gitTimers[projectId] = setTimeout(() => {
      delete state.gitTimers[projectId];
      refreshGitSummary(projectId);
    }, 350);
  }

  async function refreshGitSummary(projectId) {
    if (!projectId) return;
    try {
      const summary = await api('/api/projects/' + encodeURIComponent(projectId) + '/git/summary');
      const project = projectById(projectId);
      if (!project) return;
      const wasRepo = project.git && project.git.is_repo;
      project.git = summary;
      if (!state.popover || (state.popover.type !== 'thread-menu' && state.popover.type !== 'project-menu')) {
        renderTopbar();
        renderStatusbar();
      }
      if (state.sidePane === 'review' && state.diff && state.diff.projectId === projectId && !!wasRepo !== !!summary.is_repo) loadDiff(true);
    } catch (_) { /* ignore */ }
  }

  async function loadDiff(reset) {
    const project = activeProject();
    if (!project) { state.diff = null; renderSidePane(); return; }
    const scope = state.sideScope;
    const seq = ++state.diffSeq;
    const same = state.diff && state.diff.projectId === project.id && state.diff.scope === scope;
    const keep = reset === false && same ? state.diff.data : (same ? state.diff.data : null);
    state.diff = { projectId: project.id, scope, loading: true, error: null, data: keep };
    renderSidePane();
    try {
      const data = await api('/api/projects/' + encodeURIComponent(project.id) + '/diff?scope=' + encodeURIComponent(scope));
      if (seq !== state.diffSeq) return;
      if (!state.diff || state.diff.projectId !== project.id || state.diff.scope !== scope) return;
      state.diff = { projectId: project.id, scope, loading: false, error: null, data };
      if (scope === 'unstaged' && data.is_repo) {
        project.git = Object.assign({}, project.git || {}, { is_repo: true, additions: data.additions, deletions: data.deletions, files_changed: data.files.length });
      }
      renderSidePane();
      renderTopbar();
      renderStatusbar();
    } catch (e) {
      if (seq !== state.diffSeq) return;
      if (state.diff && state.diff.projectId === project.id && state.diff.scope === scope) {
        state.diff.loading = false;
        state.diff.error = e.message;
        renderSidePane();
      }
    }
  }

  async function stageFiles(files) {
    const project = activeProject();
    if (!project) return;
    try {
      const res = await api('/api/projects/' + encodeURIComponent(project.id) + '/git/stage', { method: 'POST', body: { files } });
      await refreshGitSummary(project.id);
      await loadDiff(true);
      if (res && res.message) toast(res.message);
    } catch (e) { toast(e.message, true); }
  }

  async function unstageFiles(files) {
    const project = activeProject();
    if (!project) return;
    try {
      const res = await api('/api/projects/' + encodeURIComponent(project.id) + '/git/unstage', { method: 'POST', body: { files } });
      await refreshGitSummary(project.id);
      await loadDiff(true);
      if (res && res.message) toast(res.message);
    } catch (e) { toast(e.message, true); }
  }

  async function initializeGit(projectId) {
    await api('/api/projects/' + encodeURIComponent(projectId) + '/git/init', { method: 'POST', body: {} });
    toast('Git repository initialized');
    await refreshGitSummary(projectId);
    if (state.sidePane === 'review' && activeProject() && activeProject().id === projectId) await loadDiff(true);
  }

  function terminalRuns(projectId) {
    if (!state.terminalRuns[projectId]) state.terminalRuns[projectId] = [];
    return state.terminalRuns[projectId];
  }

  async function runTerminalCommand(projectId, command) {
    const runs = terminalRuns(projectId);
    const run = { command, running: true, ok: null, output: '', duration_ms: 0 };
    runs.push(run);
    const paneActive = () => state.sidePane === 'terminal' && activeProject() && activeProject().id === projectId;
    if (paneActive()) { state.terminalFocus = true; renderSidePane(); }
    try {
      const res = await api('/api/projects/' + encodeURIComponent(projectId) + '/run', { method: 'POST', body: { command } });
      run.running = false;
      run.ok = !!(res && res.ok);
      run.output = (res && res.output) || '';
      run.duration_ms = (res && res.duration_ms) || 0;
    } catch (e) {
      run.running = false;
      run.ok = false;
      run.output = e.message;
    }
    if (paneActive()) renderSidePane();
    scheduleGitRefresh(projectId);
  }

  function buildReviewPane(pane, project) {
    pane.dataset.kind = 'review';
    pane.dataset.project = project.id;
    const diff = state.diff && state.diff.projectId === project.id && state.diff.scope === state.sideScope ? state.diff : null;
    const select = h('select', { 'aria-label': 'Diff scope', onchange: (e) => { state.sideScope = e.target.value === 'staged' ? 'staged' : 'unstaged'; loadDiff(true); } },
      h('option', { value: 'unstaged', text: 'Unstaged' }), h('option', { value: 'staged', text: 'Staged' }));
    select.value = state.sideScope;
    pane.append(h('div', { class: 'pane-header' },
      h('div', { class: 'pane-title' }, 'Review', h('span', { class: 'pane-project', text: project.name })),
      h('div', { class: 'pane-actions' },
        h('div', { class: 'select-wrap' }, select, icon('chevron-down')),
        button({ class: 'icon-btn small', title: 'Refresh changes', 'aria-label': 'Refresh changes', onclick: () => loadDiff(true) }, icon('refresh')),
        button({ class: 'icon-btn small', title: 'Close review', 'aria-label': 'Close review', onclick: closeSidePane }, icon('x'))
      )
    ));
    const summary = h('div', { class: 'pane-summary' });
    pane.append(summary);
    const body = h('div', { class: 'pane-body' });
    pane.append(body);

    const d = diff ? diff.data : null;
    if (d && d.is_repo) {
      summary.append(h('span', { text: d.files.length + ' file' + (d.files.length === 1 ? '' : 's') + ' changed' }));
      summary.append(h('span', { class: 'summary-stats' }, h('span', { class: 'add', text: '+' + d.additions }), h('span', { class: 'del', text: '−' + d.deletions })));
      summary.append(h('span', { class: 'pane-summary-spacer' }));
      if (!(diff && diff.loading) && d.files.length) {
        if (state.sideScope === 'unstaged') summary.append(button({ class: 'mini-btn', text: 'Stage all', onclick: () => stageFiles(null) }));
        else summary.append(button({ class: 'mini-btn', text: 'Unstage all', onclick: () => unstageFiles(null) }));
      }
    } else {
      summary.append(h('span', { text: state.sideScope === 'staged' ? 'Staged changes' : 'Unstaged changes' }));
    }

    if (diff && diff.error) { body.append(h('div', { class: 'pane-error', text: diff.error })); return; }
    if (!d) {
      body.append(h('div', { class: 'pane-loading' }, h('span', { class: 'spinner' }), ' Loading changes…'));
      return;
    }
    if (!d.is_repo) {
      body.append(h('div', { class: 'empty-state' },
        h('div', { class: 'empty-icon' }, icon('commit')),
        h('h2', { text: 'Not a Git repository' }),
        h('p', { text: 'Initialize Git in this folder to track changes, review diffs, and make commits.' }),
        button({ class: 'btn primary sm', onclick: async () => { try { await initializeGit(project.id); } catch (e) { toast(e.message, true); } } }, 'Initialize repository')
      ));
      return;
    }
    if (!d.files.length) {
      body.append(h('div', { class: 'pane-empty' },
        icon('diff'),
        h('h3', { text: state.sideScope === 'staged' ? 'Nothing staged' : 'No unstaged changes' }),
        h('p', { text: state.sideScope === 'staged' ? 'Stage files from the Unstaged view to prepare your next commit.' : 'The working tree matches the last commit. New edits will show up here.' })
      ));
      return;
    }
    for (const file of d.files) {
      const key = state.sideScope + ':' + file.path;
      const open = !state.collapsedDiff[key];
      const el = h('div', { class: 'diff-file' + (open ? ' open' : '') });
      const statusLetter = { added: 'A', deleted: 'D', renamed: 'R', modified: 'M' }[file.status] || 'M';
      const toggle = button({
        class: 'diff-file-toggle', title: file.path,
        onclick: () => { if (state.collapsedDiff[key]) delete state.collapsedDiff[key]; else state.collapsedDiff[key] = true; renderSidePane(); },
      }, icon('chevron-right', 'chevron'), h('span', { class: 'status-tag ' + (file.status || 'modified'), text: statusLetter }), h('span', { class: 'diff-path', text: file.path }));
      if (file.old_path) toggle.append(h('span', { class: 'old-path', text: '← ' + file.old_path }));
      const head = h('div', { class: 'diff-file-head' }, toggle,
        h('span', { class: 'diff-stats' }, h('span', { class: 'add', text: '+' + file.additions }), h('span', { class: 'del', text: '−' + file.deletions })));
      const actions = h('div', { class: 'diff-actions' });
      if (state.sideScope === 'unstaged') {
        actions.append(button({ class: 'mini-btn', text: 'Stage', title: 'Stage ' + file.path, onclick: () => stageFiles([file.path]) }));
        actions.append(button({ class: 'mini-btn danger', text: 'Revert', title: file.untracked ? 'Delete untracked file' : 'Discard changes in ' + file.path, onclick: () => confirmRevertFile(project, file) }));
      } else {
        actions.append(button({ class: 'mini-btn', text: 'Unstage', title: 'Unstage ' + file.path, onclick: () => unstageFiles([file.path]) }));
      }
      head.append(actions);
      el.append(head);
      if (open) {
        if (file.binary) {
          el.append(h('div', { class: 'diff-note', text: 'Binary file — no text diff shown.' }));
        } else if (!file.hunks || !file.hunks.length) {
          el.append(h('div', { class: 'diff-note', text: file.untracked ? 'Empty file.' : 'No text changes.' }));
        } else {
          const hunks = h('div', { class: 'diff-hunks' });
          for (const hunk of file.hunks) {
            hunks.append(h('div', { class: 'hunk-head', text: hunk.header }));
            for (const line of hunk.lines || []) {
              const kind = line.kind === 'add' ? 'add' : line.kind === 'del' ? 'del' : 'context';
              const sign = line.kind === 'add' ? '+' : line.kind === 'del' ? '−' : ' ';
              hunks.append(h('div', { class: 'diff-line ' + kind },
                h('span', { class: 'ln', text: line.old_no !== null && line.old_no !== undefined ? String(line.old_no) : '' }),
                h('span', { class: 'ln', text: line.new_no !== null && line.new_no !== undefined ? String(line.new_no) : '' }),
                h('span', { class: 'sign', text: sign }),
                h('span', { class: 'code', text: line.text })
              ));
            }
          }
          el.append(hunks);
          if (file.truncated) el.append(h('div', { class: 'diff-note', text: 'Large file: diff truncated.' }));
        }
      }
      body.append(el);
    }
  }

  function buildTerminalPane(pane, project) {
    pane.dataset.kind = 'terminal';
    pane.dataset.project = project.id;
    const runs = terminalRuns(project.id);
    pane.append(h('div', { class: 'pane-header' },
      h('div', { class: 'pane-title' }, 'Terminal', h('span', { class: 'pane-project', text: project.name })),
      h('div', { class: 'pane-actions' },
        runs.length ? button({ class: 'mini-btn', text: 'Clear', onclick: () => { state.terminalRuns[project.id] = []; renderSidePane(); } }) : null,
        button({ class: 'icon-btn small', title: 'Close terminal', 'aria-label': 'Close terminal', onclick: closeSidePane }, icon('x'))
      )
    ));
    const body = h('div', { class: 'pane-body terminal-body' });
    pane.append(body);
    if (!runs.length) {
      body.append(h('div', { class: 'terminal-note', text: 'Run commands in ' + project.path + '. Commands run with your user permissions and are not sent to the model.' }));
    }
    for (const run of runs) {
      const head = h('div', { class: 'terminal-run-head' });
      if (run.running) head.append(h('span', { class: 'spinner' }));
      head.append(h('span', { class: 'cmd', text: '$ ' + run.command }));
      head.append(h('span', { class: 'meta', text: run.running ? 'running…' : formatDuration(run.duration_ms) }));
      const pre = h('pre', { text: run.output || (run.running ? 'Running…' : '(no output)') });
      body.append(h('div', { class: 'terminal-run' + (!run.running && !run.ok ? ' failed' : '') }, head, pre));
    }
    const input = h('input', { type: 'text', placeholder: 'Run a command in the project folder…', spellcheck: false, autocomplete: 'off', 'aria-label': 'Command' });
    input.value = state.terminalDrafts[project.id] || '';
    input.addEventListener('input', () => { state.terminalDrafts[project.id] = input.value; });
    const submit = () => {
      const cmd = input.value.trim();
      if (!cmd) return;
      state.terminalDrafts[project.id] = '';
      runTerminalCommand(project.id, cmd);
    };
    input.addEventListener('keydown', (e) => { if (e.key === 'Enter' && !e.isComposing) { e.preventDefault(); submit(); } });
    body.append(h('div', { class: 'terminal-form' },
      h('span', { class: 'prompt', text: '$' }), input,
      button({ class: 'mini-btn', text: 'Run', onclick: submit })
    ));
    pane._terminalInput = input;
  }

  function renderSidePane() {
    const main = state.el.main;
    if (!main) return;
    const existing = main.querySelector('.side-pane');
    let oldKey = '';
    if (existing) {
      const oldBody = existing.querySelector('.pane-body');
      state.paneScrollTop = oldBody ? oldBody.scrollTop : 0;
      oldKey = (existing.dataset.kind || '') + ':' + (existing.dataset.project || '');
      existing.remove();
    }
    const kind = state.sidePane;
    if (!kind) return;
    const project = activeProject();
    if (!project) {
      // While a thread is loading there is no active project yet. Keep the pane
      // choice so it reopens as soon as the thread arrives.
      if (!(state.currentThreadId && !state.thread)) { state.sidePane = null; renderTopbar(); }
      return;
    }
    const pane = h('aside', { class: 'side-pane' });
    if (kind === 'review') buildReviewPane(pane, project);
    else buildTerminalPane(pane, project);
    main.append(pane);
    const body = pane.querySelector('.pane-body');
    if (!body) return;
    const newKey = (pane.dataset.kind || '') + ':' + (pane.dataset.project || '');
    if (kind === 'terminal') {
      body.scrollTop = body.scrollHeight;
      if (state.terminalFocus) {
        state.terminalFocus = false;
        if (pane._terminalInput) { try { pane._terminalInput.focus(); } catch (_) { /* ignore */ } }
      }
    } else if (oldKey === newKey) {
      body.scrollTop = state.paneScrollTop;
    }
  }

  /* ---------- Global listeners ---------- */

  function bindGlobalListeners() {
    document.addEventListener('keydown', (e) => {
      if (e.key !== 'Escape') return;
      if (state.modal) { closeModal(); return; }
      if (state.popover) closePopover();
    });

    document.addEventListener('pointerdown', (e) => {
      const pop = state.popover;
      if (!pop) return;
      const target = e.target;
      if (target instanceof Element && target.closest('.popover')) return;
      if (pop.anchor && target instanceof Node && (pop.anchor === target || pop.anchor.contains(target))) return;
      closePopover();
    }, true);

    document.addEventListener('click', async (e) => {
      const target = e.target instanceof Element ? e.target.closest('.copy-code') : null;
      if (!target) return;
      const block = target.closest('.code-block');
      const code = block ? block.querySelector('pre code') : null;
      if (!code) return;
      const ok = await copyText(code.textContent || '');
      const label = target.querySelector('.copy-label');
      if (ok && label) {
        label.textContent = 'Copied';
        setTimeout(() => { if (label.isConnected) label.textContent = 'Copy'; }, 1400);
      } else if (!ok) toast('Could not copy code', true);
    });

    document.addEventListener('keydown', (e) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k' && !state.modal) {
        e.preventDefault();
        if (window.innerWidth <= 860) { state.mobileSidebar = true; renderAppClasses(); }
        if (state.el.searchInput) { state.el.searchInput.focus(); state.el.searchInput.select(); }
      }
    });

    window.addEventListener('hashchange', () => { applyRoute(); });

    window.addEventListener('resize', () => {
      if (window.innerWidth > 860 && state.mobileSidebar) {
        state.mobileSidebar = false;
        renderAppClasses();
      }
    });
  }

  function startPolling() {
    setInterval(async () => {
      if (document.hidden || !state.booted) return;
      try {
        if (!state.popover) {
          const list = await api('/api/threads');
          if (!state.popover && Array.isArray(list)) {
            state.threads = list;
            renderSidebarList();
          }
        }
      } catch (_) { /* ignore */ }
      const project = activeProject();
      if (project) refreshGitSummary(project.id);
    }, 20000);
  }

  /* ---------- Boot ---------- */

  async function boot() {
    try {
      const data = await api('/api/bootstrap');
      state.settings = data.settings;
      state.projects = data.projects || [];
      state.threads = data.threads || [];
      state.dataDir = data.data_dir || '';
      state.homeDir = data.home_dir || '';
      state.version = data.version || '';
      const fallback = defaultHomeProject();
      state.homeProjectId = fallback ? fallback.id : null;
      state.booted = true;
      applyTheme();
      buildShell();
      applyTheme();
      const bootEl = document.getElementById('boot');
      if (bootEl) bootEl.classList.add('hidden');
      await applyRoute();
      startPolling();
    } catch (e) {
      state.booted = false;
      const bootEl = document.getElementById('boot');
      if (!bootEl) return;
      bootEl.classList.remove('hidden');
      bootEl.replaceChildren();
      const logo = h('span', { class: 'logo-mark logo-lg' });
      logo.innerHTML = '<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9.2 8.2 5.8 12l3.4 3.8M14.8 8.2 18.2 12l-3.4 3.8"/></svg>';
      bootEl.append(logo, h('div', { class: 'boot-name', text: 'OpenCodex' }),
        h('div', { class: 'boot-error', text: 'Could not load the local workspace. ' + (e && e.message ? e.message : '') }),
        button({ class: 'btn primary', text: 'Try again', onclick: () => { const note = h('div', { class: 'boot-note' }, h('span', { class: 'spinner' }), ' Loading your local workspace…'); bootEl.replaceChildren(logo, h('div', { class: 'boot-name', text: 'OpenCodex' }), note); boot(); } })
      );
    }
  }

  bindGlobalListeners();
  boot();
})();
