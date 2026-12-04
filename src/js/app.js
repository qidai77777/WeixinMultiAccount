/* ============================================================
   app.js —— 应用外壳：主题、路由、轮询、右键菜单
   ============================================================ */
const CtxMenu = {
    el: null,
    show(items, x, y) {
        const el = $('#ctx-menu');
        el.innerHTML = items.map((it) => {
            if (it.type === 'sep') return '<div class="ctx-sep"></div>';
            return `<button class="ctx-item ${it.danger ? 'danger' : ''}">
                <span class="ctx-ico" data-icon="${it.icon || ''}"></span>${esc(it.label)}</button>`;
        }).join('');
        Icons.mount(el);
        el.classList.add('on');
        // 先显示再量尺寸，避免贴着右/下边界溢出
        const rect = el.getBoundingClientRect();
        const left = Math.min(x, window.innerWidth - rect.width - 8);
        const top = Math.min(y, window.innerHeight - rect.height - 8);
        el.style.left = `${Math.max(8, left)}px`;
        el.style.top = `${Math.max(8, top)}px`;

        const acts = items.filter((it) => it.type !== 'sep');
        el.querySelectorAll('.ctx-item').forEach((btn, i) => {
            btn.onclick = (e) => {
                e.stopPropagation();
                this.hide();
                acts[i]?.onClick?.();
            };
        });
    },
    hide() {
        $('#ctx-menu').classList.remove('on');
    },
};

const App = {
    page: 'accounts',
    state: { app: null, platform: null, global: {} },
    accountTimer: null,
    badgeTimer: null,

    /* ---------------- 启动 ---------------- */
    async boot() {
        this.bindShell();
        Icons.mount(document);
        LogsView.bind();

        let payload;
        try {
            payload = await api.bootstrap();
        } catch (e) {
            toast(`初始化失败：${e}`, 'err');
            return;
        }

        this.state.app = payload.app;
        this.state.platform = payload.platform;
        this.state.global = payload.global || {};

        $('#app-version').textContent = `v${payload.app?.version || '0.1.0'}`;
        await this.applyTheme(this.state.global.theme || 'dark', false);

        AccountsView.init({ accounts: payload.accounts });
        this.syncHealth();
        LogsView.updateBadge();

        this.startPolling();
        this.autoAdapt();

        const checks = payload.platform?.checks || [];
        if (!checks.every((c) => c.ok)) {
            toast('还没识别到微信 4.x，请到「设置」里确认三处路径', 'err');
        }
    },

    /* ---------------- 标题栏 / 顶部导航 ---------------- */
    bindShell() {
        $$('.mtab').forEach((el) => {
            el.onclick = () => this.navigate(el.dataset.page);
        });
        $('#nav-platform').onclick = () => this.navigate('home');
        $('#nav-settings').innerHTML = Icons.get('settings');
        $('#nav-settings').onclick = () => this.navigate('settings');

        $('#win-min').innerHTML = Icons.get('minimize');
        $('#win-max').innerHTML = Icons.get('maximize');
        $('#win-close').innerHTML = Icons.get('close');
        $('#btn-theme').innerHTML = Icons.get('moon');

        $('#win-min').onclick = () => api.winMin();
        $('#win-max').onclick = () => api.winMax();
        $('#win-close').onclick = () => api.winClose();

        $('#btn-theme').onclick = async () => {
            const cur = this.state.global.theme || 'dark';
            const next = cur === 'light' ? 'dark' : 'light';
            await this.applyTheme(next, true);
            if (this.page === 'settings') SettingsView.render();
        };

        $('#home-scan').onclick = () => ToolsView.scan(true).then(() => HomeView.load());
        $('#home-new').onclick = () => this.newAccount();
        $('#tools-refresh').onclick = () => ToolsView.load();
        $('#tools-scan').onclick = () => ToolsView.scan(true);
        $('#settings-detect').onclick = () => this.detectPaths(true);

        document.addEventListener('mousedown', (e) => {
            if (!e.target.closest('#ctx-menu')) CtxMenu.hide();
        });
        // 屏蔽 WebView2 默认右键菜单（检查 / 另存为 / 刷新等），自绘菜单不受影响
        document.addEventListener('contextmenu', (e) => e.preventDefault());
        document.addEventListener('keydown', (e) => {
            if (e.key === 'Escape') {
                CtxMenu.hide();
            }
            // 禁掉开发者工具快捷键（F12 / Ctrl+Shift+I / Ctrl+Shift+J / Ctrl+U）
            if (e.key === 'F12'
                || ((e.ctrlKey || e.metaKey) && e.shiftKey && ['I', 'J', 'C'].includes(e.key.toUpperCase()))
                || ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'u')) {
                e.preventDefault();
                return;
            }
            if (e.key === 'F5') {
                e.preventDefault();
                this.refreshAccounts(true);
                this.autoAdapt();
                if (this.page === 'home') HomeView.load();
            }
            if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'f') {
                e.preventDefault();
                this.navigate('accounts');
                $('#acc-search')?.focus();
            }
        });
        window.addEventListener('blur', () => CtxMenu.hide());
    },

    /* ---------------- 主题 ---------------- */
    async applyTheme(theme, persist) {
        const mode = theme === 'auto'
            ? (window.matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark')
            : theme;
        document.documentElement.dataset.theme = mode;
        this.state.global.theme = theme;
        $('#btn-theme').innerHTML = Icons.get(mode === 'dark' ? 'moon' : 'sun');
        if (persist) {
            await api.saveGlobal({ theme });
            toast(mode === 'dark' ? '已切换深色' : '已切换浅色');
        }
    },

    /* ---------------- 路由 ---------------- */
    navigate(page) {
        if (page === 'home') HomeView.load();
        if (page === 'tools') ToolsView.load();
        if (page === 'logs') LogsView.load(true);
        if (page === 'settings') SettingsView.render();

        this.page = page;
        $$('.mtab').forEach((el) => el.classList.toggle('active', el.dataset.page === page));
        $('#nav-platform').classList.toggle('active', page === 'home');
        $('#nav-settings').classList.toggle('active', page === 'settings');
        $$('.page').forEach((el) => el.classList.toggle('active', el.id === `page-${page}`));
    },

    /* ---------------- 健康状态 ---------------- */
    syncHealth() {
        const checks = this.state.platform?.checks || [];
        const ok = checks.filter((c) => c.ok).length;
        const ver = this.state.platform?.short_version || '';
        const dot = $('#platform-dot');
        const text = $('#topbar-foot');
        $('#platform-ver').textContent = ver || '未识别';
        dot.className = 'foot-dot';
        if (!checks.length || ok === 0) {
            dot.classList.add('err');
            text.textContent = '未找到微信 4.x';
            return;
        }
        if (ok < checks.length) {
            dot.classList.add('warn');
            text.textContent = `${checks.length - ok} 项路径待修复`;
        } else {
            dot.classList.add('ok');
            text.textContent = '微信 4.x 已就绪';
        }
    },

    /* ---------------- 数据刷新 ---------------- */
    async refreshAccounts(manual) {
        try {
            const list = await api.getAccounts(!!manual);
            AccountsView.setData(list);
            if (manual) toast(`已刷新，共 ${list.length} 个账号`);
        } catch (e) {
            if (manual) toast(String(e), 'err');
        }
    },

    async detectPaths(save) {
        const r = await run(() => api.detectPaths(save), () => '路径探测完成');
        if (!r) return;
        this.state.platform = r.platform;
        this.syncHealth();
        if (this.page === 'settings') SettingsView.render();
        if (this.page === 'home') HomeView.load();
    },

    async newAccount() {
        const name = await run(
            () => api.createCoexist(),
            (r) => `已创建 ${r}，点击账号卡片即可启动并登录`);
        if (!name) return;
        await this.refreshAccounts();
        this.navigate('accounts');
    },

    /* ---------------- 自动适配 ---------------- */
    // 微信升级后（版本号变化）在后台重新扫描特征码，旧版本缓存由后端清理。
    async autoAdapt() {
        try {
            const r = await api.scanPatches(false);
            if (!r || !r.report) return;
            if (this.page === 'tools') await ToolsView.load();
            if (this.page === 'home') await HomeView.load();
            const channels = [...(r['anti-revoke'] || []), ...(r.coexist || [])];
            const adapted = channels.filter((c) => c.adapted).length;
            const ver = r.version ? `微信 v${r.version} ` : '';
            if (!adapted) {
                toast(`${ver}暂无可用特征码，等待软件更新适配`);
            } else if (adapted === channels.length) {
                toast(`${ver}已自动重新适配`);
            } else {
                toast(`${ver}已适配 ${adapted}/${channels.length} 个渠道，其余待软件更新`);
            }
        } catch (e) {
            // 路径未识别或权限不足时静默，工具页会显示具体状态
        }
    },

    /* ---------------- 轮询 ---------------- */
    startPolling() {
        clearInterval(this.accountTimer);
        clearInterval(this.badgeTimer);
        this.accountTimer = setInterval(() => this.refreshAccounts(false), 5000);
        this.badgeTimer = setInterval(() => LogsView.updateBadge(), 30000);
    },
};

window.addEventListener('DOMContentLoaded', () => App.boot());
