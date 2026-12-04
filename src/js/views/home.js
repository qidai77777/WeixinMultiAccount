/* ============================================================
   home.js —— 主页工作台：环境健康、账号规模、补丁概览
   ============================================================ */
const HomeView = {
    data: null,

    async load() {
        const body = $('#home-body');
        if (!this.data) body.innerHTML = '<div class="hint">正在读取微信 4.x 状态…</div>';
        try {
            this.data = await api.dashboard();
        } catch (e) {
            toast(`读取状态失败：${e}`, 'err');
            return;
        }
        const keep = body.scrollTop;
        this.render();
        body.scrollTop = keep;
    },

    render() {
        const d = this.data;
        if (!d) return;
        const p = d.platform || {};
        const c = d.counts || {};
        const checks = p.checks || [];
        const okCount = checks.filter((x) => x.ok).length;

        const health = okCount === 3 ? 'ok' : okCount === 0 ? 'err' : 'warn';
        const healthText = okCount === 3 ? '环境就绪' : `${3 - okCount} 项待修复`;

        const patchRow = (label, key, desc) => {
            const m = (d.patches || {})[key] || {};
            const adapted = m.adapted || 0;
            const on = m.on || 0;
            const state = !m.scanned
                ? '<span class="patch-state na">待扫描</span>'
                : !adapted
                    ? '<span class="patch-state na">待软件更新适配</span>'
                    : on > 0
                        ? `<span class="patch-state on">已开启 ${on} 项</span>`
                        : '<span class="patch-state off">未开启</span>';
            return `
                <div class="patch-line">
                    <div class="patch-name">${label}</div>
                    <div class="patch-meta">${desc} · 已适配 ${adapted}/${m.total || 0}</div>
                    ${state}
                </div>`;
        };

        $('#home-body').innerHTML = `
            <div class="hero">
                <div class="hero-logo">微</div>
                <div class="hero-main">
                    <div class="hero-title">
                        微信 4.x
                        <span class="chip">${p.version ? `v${esc(p.version)}` : '版本未知'}</span>
                        <span class="chip ${health === 'ok' ? 'green' : health === 'warn' ? 'amber' : 'red'}">${healthText}</span>
                    </div>
                    <div class="hero-sub">
                        微信 4.x · ${d.processes || 0} 个微信进程 · 运行中账号 ${c.running || 0} 个
                        ${d.elevated ? ' · 以管理员身份运行（启动时会降权）' : ''}
                    </div>
                </div>
                <div class="hero-actions">
                    <button class="btn ghost" id="hero-kill" data-icon="shield">查杀互斥体</button>
                </div>
            </div>

            <div class="stat-row">
                <div class="stat"><div class="stat-k">账号总数</div><div class="stat-v">${c.total || 0}</div></div>
                <div class="stat"><div class="stat-k">运行中</div><div class="stat-v">${c.running || 0}<small>个窗口</small></div></div>
                <div class="stat"><div class="stat-k">未运行</div><div class="stat-v">${Math.max((c.total || 0) - (c.running || 0), 0)}</div></div>
                <div class="stat"><div class="stat-k">失效账号</div><div class="stat-v">${c.invalid || 0}</div></div>
            </div>

            <div class="grid-2" style="margin-top:16px">
                <div class="panel">
                    <div class="panel-head">
                        <h3>路径检查</h3>
                        <span class="sub">微信 4.x 的三处关键位置</span>
                        <div class="right">
                            <button class="btn ghost tiny" id="home-detect" data-icon="search">重新探测</button>
                        </div>
                    </div>
                    ${checks.map((x) => `
                        <div class="check-item ${levelClass(x.level)}">
                            <span class="check-dot ${levelClass(x.level)}"></span>
                            <div class="check-main">
                                <div class="check-title">${x.kind === 'inst_path' ? '主程序 Weixin.exe' : x.kind === 'data_dir' ? '数据目录 xwechat_files' : '版本资源 Weixin.dll'}</div>
                                <div class="check-path">${esc(x.normalized || '未设置')}</div>
                            </div>
                            <span class="check-msg">${esc(x.message)}</span>
                            <button class="btn ghost tiny" data-open="${x.kind}" data-path="${esc(x.normalized)}">打开</button>
                        </div>`).join('')}
                </div>

                <div class="panel">
                    <div class="panel-head">
                        <h3>补丁概览</h3>
                        <span class="sub">按渠道适配当前微信版本</span>
                        <div class="right">
                            <button class="btn ghost tiny" id="home-tools">去管理</button>
                        </div>
                    </div>
                    ${patchRow('防撤回', 'anti-revoke', '保留撤回消息')}
                </div>
            </div>`;

        Icons.mount($('#home-body'));

        $('#hero-kill').onclick = async () => {
            const n = await run(() => api.killMutex());
            if (n !== undefined) {
                toast(n ? `已关闭 ${n} 个互斥体句柄` : '没有需要关闭的互斥体');
                this.load();
            }
        };
        $('#home-detect').onclick = () => App.detectPaths(true).then(() => this.load());
        $('#home-tools').onclick = () => App.navigate('tools');
        $$('#home-body [data-open]').forEach((btn) => {
            btn.onclick = () => {
                const kind = btn.dataset.open;
                if (kind === 'inst_path') api.openInstallDir();
                else if (kind === 'data_dir') api.openDataDir();
                else api.openDllDir();
            };
        });
    },
};
