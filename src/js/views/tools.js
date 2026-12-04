/* ============================================================
   tools.js —— 实用工具：账号程序、补丁渠道、目录
   ============================================================ */
const ToolsView = {
    patch: null,
    platform: null,
    loading: false,

    async load() {
        if (this.loading) return;
        this.loading = true;
        const body = $('#tools-body');
        if (!this.patch) body.innerHTML = '<div class="hint">正在读取补丁状态…</div>';
        try {
            const [patch, pl] = await Promise.all([api.getPatchStatus(), api.bootstrap()]);
            this.patch = patch;
            this.platform = pl.platform;
        } catch (e) {
            toast(`读取补丁状态失败：${e}`, 'err');
        } finally {
            this.loading = false;
        }
        this.render();
    },

    render() {
        const p = this.platform || {};
        const patch = this.patch || {};
        const ver = patch.version ? `v${patch.version}` : '版本未知';
        const waitingPatch = [...(patch['anti-revoke'] || []), ...(patch['coexist'] || [])]
            .some((ch) => ch.scanned && !ch.adapted);

        const channelList = (modeKey) => {
            const list = patch[modeKey] || [];
            if (!list.length) return '<div class="hint">当前版本没有可用的渠道条目。</div>';
            return `<div class="channel-list">${list.map((ch) => {
                const applicable = ch.status !== null && ch.status !== undefined;
                const on = applicable ? ch.status === true : false;
                const disabled = !applicable || !ch.enabled;
                const stateChip = !ch.scanned
                    ? '<span class="chip">未扫描</span>'
                    : !ch.adapted
                        ? '<span class="chip amber" title="当前微信版本暂无可用特征码，等待软件更新适配，无需重装微信">待软件更新</span>'
                        : applicable
                            ? `<span class="chip ${on ? 'green' : ''}">${on ? '已开启' : '可开启'}</span>`
                            : '<span class="chip">状态未知</span>';
                return `
                    <div class="channel-item">
                        <span class="channel-name">${esc(ch.alias || ch.id)}</span>
                        <span class="channel-desc" title="${esc(ch.introduce || '')}">${esc(ch.introduce || '')}</span>
                        ${stateChip}
                        <button class="switch ${on ? 'on' : ''}" data-mode="${modeKey}" data-channel="${esc(ch.id)}"
                            ${disabled ? 'disabled' : ''} title="${disabled ? '当前版本不可用' : '点击切换'}"></button>
                    </div>`;
            }).join('')}</div>`;
        };

        $('#tools-body').innerHTML = `
        <div class="tool-grid">
            <div class="panel">
                <div class="panel-head"><h3>账号</h3><span class="sub">${esc(ver)} · 每个账号独立运行</span></div>
                <div class="hint" style="margin-bottom:12px">
                    每个账号使用独立的登录态，互不影响。新建账号后即可在列表里点击登录。
                </div>
                <div class="field">
                    <div class="field-label">登录窗尺寸（宽*高）</div>
                    <div class="field-row">
                        <input class="input mono" id="login-size" value="${esc(p.login_size || '')}" placeholder="例如 340*520" />
                        <button class="btn ghost" id="size-read" data-icon="scan">读取</button>
                        <button class="btn ghost" id="size-save">保存</button>
                    </div>
                    <div class="hint">启动账号时按这个尺寸把登录窗铺成网格；单开时也会使用该尺寸。</div>
                </div>
                <div class="field-row">
                    <button class="btn primary" id="coexist-btn" data-icon="layers">新建账号</button>
                    <button class="btn ghost" id="coexist-scan" data-icon="refresh">扫描适配</button>
                </div>
                <div class="hint">创建完成后，新账号会出现在账号列表；点击卡片即可启动并登录。</div>
                ${(patch['coexist'] || []).some((ch) => ch.scanned && !ch.adapted)
                    ? '<div class="hint" style="margin-top:8px">当前微信版本暂无共存特征码，新建账号会提示等待软件更新适配。</div>'
                    : ''}
            </div>

            <div class="panel">
                <div class="panel-head">
                    <h3>防撤回</h3>
                    <span class="sub">按渠道选择处理方式</span>
                </div>
                ${channelList('anti-revoke')}
                ${waitingPatch ? '<div class="hint" style="margin-top:10px">当前微信版本（' + esc(ver) + '）有部分渠道暂无可用特征码，等待本软件更新适配即可，不需要重装微信。</div>' : ''}
                <div class="hint" style="margin-top:10px">渠道之间互斥：开启一个会自动关掉同组其它渠道。</div>
            </div>

            <div class="panel">
                <div class="panel-head"><h3>目录与日志</h3><span class="sub">常用位置</span></div>
                <div class="field-row" style="flex-wrap:wrap;gap:8px">
                    <button class="btn ghost" data-open="install" data-icon="folder">安装目录</button>
                    <button class="btn ghost" data-open="data" data-icon="folder">数据目录</button>
                    <button class="btn ghost" data-open="dll" data-icon="folder">版本资源</button>
                    <button class="btn ghost" data-open="config" data-icon="folder">微信配置</button>
                    <button class="btn ghost" data-open="user" data-icon="folder">用户数据</button>
                    <button class="btn ghost" data-open="logs" data-icon="folder">运行日志</button>
                </div>
                <div class="hint" style="margin-top:12px">配置文件：<span class="mono" style="color:var(--muted)">%APPDATA%\\WeixinMultiAccount\\UserFiles</span></div>
            </div>
        </div>`;

        Icons.mount($('#tools-body'));
        this.bind();
    },

    bind() {
        $('#size-read').onclick = async () => {
            const size = await run(() => api.fetchLoginSize());
            if (size) {
                $('#login-size').value = size;
                toast(`已读取登录窗尺寸 ${size}`);
            }
        };
        $('#size-save').onclick = async () => {
            const v = $('#login-size').value.trim();
            await run(() => api.saveSetting('login_size', v), '登录窗尺寸已保存');
        };

        $('#coexist-btn').onclick = async () => {
            const name = await run(() => api.createCoexist());
            if (name) {
                toast(`已创建账号 ${name}`);
                App.refreshAccounts();
                this.load();
            }
        };
        $('#coexist-scan').onclick = () => this.scan(true);

        $$('#tools-body [data-mode][data-channel]').forEach((sw) => {
            sw.onclick = async () => {
                const mode = sw.dataset.mode;
                const channel = sw.dataset.channel;
                const target = !sw.classList.contains('on');
                const r = await run(() => api.togglePatch(mode, channel, target));
                if (r) {
                    toast(r.message || '已切换');
                    await this.load();
                }
            };
        });

        $$('#tools-body [data-open]').forEach((btn) => {
            btn.onclick = () => {
                const map = {
                    install: api.openInstallDir,
                    data: api.openDataDir,
                    dll: api.openDllDir,
                    config: api.openConfigDir,
                    user: api.openUserDir,
                    logs: api.openLogDir,
                };
                (map[btn.dataset.open] || (() => {}))();
            };
        });
    },

    async scan(force) {
        const r = await run(() => api.scanPatches(force));
        if (r) {
            this.patch = r;
            this.render();
            const channels = [...(r['anti-revoke'] || []), ...(r.coexist || [])];
            const adapted = channels.filter((c) => c.adapted).length;
            if (!adapted) {
                toast('当前微信版本暂无可用特征码，等待软件更新适配');
            } else {
                toast(`适配扫描完成（${r.version || '未知版本'}），${adapted}/${channels.length} 个渠道可用`);
            }
        }
    },
};
