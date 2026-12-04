/* ============================================================
   settings.js —— 设置页（外观 / 路径 / 数据）
   ============================================================ */
const SettingsView = {
    render() {
        const p = App.state.platform || {};
        const g = App.state.global || {};
        const theme = g.theme || 'dark';
        const checks = p.checks || [];
        const checkOf = (kind) => checks.find((c) => c.kind === kind) || { level: 'error', message: '未设置', normalized: '' };

        const pathField = (kind, label, hint, placeholder) => {
            const c = checkOf(kind);
            return `
            <div class="field">
                <div class="field-label">${label}</div>
                <div class="field-row">
                    <input class="input mono" data-path="${kind}" value="${esc(p[kind] || '')}" placeholder="${placeholder}" spellcheck="false" />
                    <button class="btn ghost" data-check="${kind}" data-icon="check">校验</button>
                    <button class="btn ghost" data-browse="${kind}" data-icon="folder">打开</button>
                </div>
                <div class="hint" style="color:${c.level === 'ok' ? 'var(--green)' : c.level === 'warn' ? 'var(--amber)' : 'var(--red)'}">
                    ${esc(c.message)}${c.level === 'ok' || !c.normalized ? '' : ` · ${esc(hint)}`}
                </div>
            </div>`;
        };

        $('#settings-body').innerHTML = `
        <div class="grid-2">
            <div class="panel">
                <div class="panel-head"><h3>微信 4.x 路径</h3><span class="sub">改完自动保存并校验</span></div>
                ${pathField('inst_path', '主程序', '选择安装目录下的 Weixin.exe', 'C:\\Program Files\\Tencent\\Weixin\\Weixin.exe')}
                ${pathField('data_dir', '数据目录', '应包含 all_users 子目录', 'D:\\xwechat_files')}
                ${pathField('dll_dir', '版本资源目录', '应包含 Weixin.dll（版本号子目录）', 'C:\\Program Files\\Tencent\\Weixin\\4.1.0.15')}
                <div class="hint">路径识别顺序：已保存 → 注册表 → 运行中进程 → 常见位置推测。</div>
            </div>

            <div class="panel">
                <div class="panel-head"><h3>外观</h3><span class="sub">立即生效并记住</span></div>
                <div class="seg" id="theme-seg">
                    <button data-theme="dark" class="${theme === 'dark' ? 'active' : ''}">深色</button>
                    <button data-theme="light" class="${theme === 'light' ? 'active' : ''}">浅色</button>
                    <button data-theme="auto" class="${theme === 'auto' ? 'active' : ''}">跟随系统</button>
                </div>
                <div class="hint" style="margin-top:10px">默认使用深色主题，可切换浅色或跟随系统；所有页面共用同一套配色变量。</div>
            </div>
        </div>

        <div class="panel" style="margin-top:16px">
            <div class="panel-head"><h3>数据与配置</h3><span class="sub">本地 JSON 配置</span></div>
            <div class="kv-list">
                <div class="kv"><span class="kv-k">配置根目录</span><span class="kv-v">${esc(p.paths?.root || '')}</span>
                    <button class="btn ghost tiny kv-act" data-open="user">打开</button></div>
                <div class="kv"><span class="kv-k">UserFiles</span><span class="kv-v">${esc(p.paths?.data || '')}</span>
                    <button class="btn ghost tiny kv-act" data-open="user">打开</button></div>
                <div class="kv"><span class="kv-k">日志目录</span><span class="kv-v">${esc(p.paths?.logs || '')}</span>
                    <button class="btn ghost tiny kv-act" data-open="logs">打开</button></div>
                <div class="kv"><span class="kv-k">微信配置</span><span class="kv-v">${esc(p.config_dir || '未找到 all_users\\config')}</span>
                    <button class="btn ghost tiny kv-act" data-open="config">打开</button></div>
            </div>
            <div class="hint" style="margin-top:12px">
                账号备注与隐藏状态存 <b>SwAccData.json</b>；路径与登录窗尺寸存 <b>LocalSwConfig.json</b>；
                补丁适配缓存存 <b>SwCache.json</b>。pid / hwnd 只放内存，关掉程序即失效。
            </div>
        </div>`;

        Icons.mount($('#settings-body'));
        this.bind();
    },

    bind() {
        $$('#settings-body [data-path]').forEach((input) => {
            const save = async () => {
                const kind = input.dataset.path;
                const path = input.value.trim();
                if (path === (App.state.platform[kind] || '')) return;
                const r = await run(() => api.savePath(kind, path));
                if (!r) return;
                App.state.platform = r.platform;
                toast(r.check.ok ? '路径已保存' : `已保存：${r.check.message}`, r.check.ok ? 'ok' : 'err');
                this.render();
                App.syncHealth();
            };
            input.addEventListener('blur', save);
            input.addEventListener('keydown', (e) => { if (e.key === 'Enter') input.blur(); });
        });

        $$('#settings-body [data-check]').forEach((btn) => {
            btn.onclick = async () => {
                const kind = btn.dataset.check;
                const input = $(`#settings-body [data-path="${kind}"]`);
                const r = await run(() => api.checkPath(kind, input.value.trim()));
                if (r) toast(`${r.message}`, r.ok ? 'ok' : 'err');
            };
        });

        $$('#settings-body [data-browse]').forEach((btn) => {
            btn.onclick = () => {
                const map = { inst_path: api.openInstallDir, data_dir: api.openDataDir, dll_dir: api.openDllDir };
                (map[btn.dataset.browse] || (() => {}))();
            };
        });

        $$('#settings-body [data-open]').forEach((btn) => {
            btn.onclick = () => {
                const map = {
                    user: api.openUserDir,
                    logs: api.openLogDir,
                    config: api.openConfigDir,
                    data: api.openDataDir,
                    dll: api.openDllDir,
                    install: api.openInstallDir,
                };
                (map[btn.dataset.open] || (() => {}))();
            };
        });

        $$('#theme-seg button').forEach((btn) => {
            btn.onclick = async () => {
                await App.applyTheme(btn.dataset.theme, true);
                $$('#theme-seg button').forEach((b) => b.classList.toggle('active', b === btn));
            };
        });
    },
};
