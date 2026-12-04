/* ============================================================
   bridge.js —— 前端统一后端入口
   ============================================================ */
const invoke = window.__TAURI__.core.invoke;

const api = {
    /* 启动与工作台 */
    bootstrap: () => invoke('bootstrap'),
    dashboard: () => invoke('dashboard'),

    /* 路径与设置 */
    detectPaths: (save) => invoke('detect_paths', { save }),
    savePath: (kind, path) => invoke('save_path', { kind, path }),
    checkPath: (kind, path) => invoke('check_path', { kind, path }),
    saveSetting: (key, value) => invoke('save_setting', { key, value }),
    saveGlobal: (patch) => invoke('save_global', { patch }),

    /* 账号 */
    getAccounts: (force) => invoke('get_accounts', { force: !!force }),
    accountAvatar: (acc) => invoke('account_avatar', { acc }),
    updateAccount: (acc, patch) => invoke('update_account', { acc, patch }),
    deleteAccount: (acc) => invoke('delete_account', { acc }),
    resetAccount: (acc) => invoke('reset_account', { acc }),

    /* 补丁 */
    scanPatches: (force) => invoke('scan_patches', { force }),
    getPatchStatus: () => invoke('get_patch_status'),
    togglePatch: (mode, channel, target) => invoke('toggle_patch', { mode, channel, target }),
    setChannelEnabled: (mode, channel, enabled) => invoke('set_channel_enabled', { mode, channel, enabled }),

    /* 账号程序 */
    createCoexist: () => invoke('create_coexist'),
    deleteCoexist: (accs) => invoke('delete_coexist', { accs }),
    rebuildCoexist: (accs) => invoke('rebuild_coexist', { accs }),

    /* 进程 / 登录 */
    killMutex: () => invoke('kill_mutex'),
    loginAccounts: (accs) => invoke('login_accounts', { accs }),
    quitAccount: (acc) => invoke('quit_account', { acc }),
    switchWindow: (acc) => invoke('switch_window', { acc }),
    fetchLoginSize: () => invoke('fetch_login_size'),

    /* 目录 / 日志 */
    openConfigDir: () => invoke('open_config_dir'),
    openDllDir: () => invoke('open_dll_dir'),
    openInstallDir: () => invoke('open_install_dir'),
    openDataDir: () => invoke('open_data_dir'),
    openLogDir: () => invoke('open_log_dir'),
    openUserDir: () => invoke('open_user_dir'),
    openPath: (path) => invoke('open_path', { path }),
    readLog: (lines) => invoke('read_log', { lines }),
    logPath: () => invoke('log_path'),

    /* 窗口 */
    winMin: () => invoke('win_minimize'),
    winMax: () => invoke('win_toggle_maximize'),
    winClose: () => invoke('win_close'),
};

/* ---------------- 小工具 ---------------- */

const $ = (sel, root) => (root || document).querySelector(sel);
const $$ = (sel, root) => Array.from((root || document).querySelectorAll(sel));

const esc = (s) => String(s == null ? '' : s)
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;')
    .replace(/'/g, '&#39;');

function fmtMs(ms) {
    if (!ms || ms < 0) return '—';
    if (ms < 1000) return `${Math.round(ms)}ms`;
    const s = ms / 1000;
    if (s < 60) return `${s.toFixed(1)}s`;
    const m = Math.floor(s / 60);
    return `${m}m${Math.round(s % 60)}s`;
}

function fmtTime(ts) {
    if (!ts) return '—';
    const d = new Date(ts);
    const p = (n) => String(n).padStart(2, '0');
    return `${p(d.getHours())}:${p(d.getMinutes())}:${p(d.getSeconds())}`;
}

function fmtDateTime(ts) {
    if (!ts) return '—';
    const d = new Date(ts);
    const p = (n) => String(n).padStart(2, '0');
    return `${d.getMonth() + 1}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

function shortId(id, n) {
    const s = String(id || '');
    return s.length > (n || 16) ? `${s.slice(0, n || 16)}…` : s;
}

/* ---------------- Toast ---------------- */

function toast(msg, type) {
    const box = $('#toasts');
    if (!box) return;
    const el = document.createElement('div');
    el.className = `toast ${type === 'err' ? 'err' : 'ok'}`;
    el.textContent = String(msg);
    box.appendChild(el);
    setTimeout(() => {
        el.classList.add('out');
        setTimeout(() => el.remove(), 280);
    }, 2800);
}

/* ---------------- Modal ---------------- */

function modal({ title, body = '', okText = '确定', cancelText = '取消', danger = false, input = null, placeholder = '' }) {
    return new Promise((resolve) => {
        const root = $('#modal-root');
        root.classList.add('on');
        root.innerHTML = `
            <div class="modal-mask"></div>
            <div class="modal">
                <h3>${esc(title)}</h3>
                ${body ? `<p>${esc(body)}</p>` : ''}
                ${input !== null ? `<input class="input" id="modal-input" placeholder="${esc(placeholder)}" value="${esc(input)}" spellcheck="false" />` : ''}
                <div class="actions">
                    ${cancelText ? `<button class="btn ghost" id="modal-cancel">${esc(cancelText)}</button>` : ''}
                    <button class="btn ${danger ? 'danger' : 'primary'}" id="modal-ok">${esc(okText)}</button>
                </div>
            </div>`;
        const close = (val) => {
            root.classList.remove('on');
            root.innerHTML = '';
            document.removeEventListener('keydown', onKey);
            resolve(val);
        };
        const inp = $('#modal-input');
        const ok = () => {
            if (input !== null && !inp.value.trim()) return;
            close(input !== null ? inp.value.trim() : true);
        };
        $('#modal-ok').onclick = ok;
        const c = $('#modal-cancel');
        if (c) c.onclick = () => close(null);
        $('.modal-mask', root).onclick = () => close(null);
        const onKey = (e) => {
            if (e.key === 'Escape') close(null);
            if (e.key === 'Enter' && inp) ok();
        };
        document.addEventListener('keydown', onKey);
        if (inp) { inp.focus(); inp.select(); }
    });
}

const confirmBox = (title, body, danger = true) =>
    modal({ title, body, okText: '确定', cancelText: '取消', danger }).then((v) => v === true);

const promptBox = (title, value = '', placeholder = '', body = '') =>
    modal({ title, body, input: value, placeholder, okText: '保存', cancelText: '取消' });

/* ---------------- 进度条 ---------------- */

let progressTimer = null;
function progressStart() {
    const el = $('#progress');
    if (!el) return;
    clearTimeout(progressTimer);
    el.classList.add('on');
    el.style.width = '16%';
    progressTimer = setTimeout(() => { el.style.width = '68%'; }, 240);
}
function progressStop() {
    const el = $('#progress');
    if (!el) return;
    clearTimeout(progressTimer);
    el.style.width = '100%';
    setTimeout(() => {
        el.classList.remove('on');
        setTimeout(() => { el.style.width = '0'; }, 220);
    }, 200);
}

/** 统一的后台调用：进度条 + 错误提示（返回 undefined 表示失败） */
async function run(fn, okMsg) {
    progressStart();
    try {
        const r = await fn();
        if (okMsg) toast(typeof okMsg === 'function' ? okMsg(r) : okMsg);
        return r;
    } catch (e) {
        toast(String(e), 'err');
        return undefined;
    } finally {
        progressStop();
    }
}

/* ---------------- 状态色 ---------------- */

function levelClass(level) {
    return ['ok', 'warn', 'error'].includes(level) ? level : 'error';
}
