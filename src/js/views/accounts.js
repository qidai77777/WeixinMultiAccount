/* ============================================================
   accounts.js —— 账号管理页：卡片网格 + 搜索 + 卡片操作
   ============================================================ */
const AccountsView = {
    accounts: [],
    query: '',
    selected: new Set(),
    suppressClickUntil: 0,
    ready: false,
    avatars: new Map(),      // `${id}:${ver}` → data URL
    avatarPending: new Set(),

    init(payload) {
        this.setData(payload.accounts || []);
        this.bind();
    },

    setData(accounts) {
        this.accounts = accounts || [];
        const selectable = new Set(
            this.accounts.filter((a) => !a.running && !a.invalid).map((a) => a.id)
        );
        for (const id of [...this.selected]) {
            if (!selectable.has(id)) this.selected.delete(id);
        }
        this.render();
    },

    bind() {
        const search = $('#acc-search');
        search.addEventListener('input', () => {
            this.query = search.value.trim().toLowerCase();
            $('#search-clear').hidden = !this.query;
            this.renderGrid();
        });
        $('#search-clear').onclick = () => {
            search.value = '';
            this.query = '';
            $('#search-clear').hidden = true;
            this.renderGrid();
            search.focus();
        };

        $('#acc-refresh').onclick = () => App.refreshAccounts(true);
        $('#acc-new').onclick = () => App.newAccount();
        $('#acc-start-all').onclick = () => this.startAll();
        $('#acc-sum').addEventListener('click', (e) => {
            if (e.target.closest('#acc-clear-selection')) this.clearSelection();
        });

        const grid = $('#account-grid');
        const surface = $('#page-accounts .scroll') || grid;
        this.bindMarquee(surface);
        grid.addEventListener('change', (e) => {
            const check = e.target.closest('.acc-check');
            if (!check) return;
            this.toggleSelect(check.dataset.id, check.checked);
        });
        grid.addEventListener('click', (e) => {
            if (Date.now() < this.suppressClickUntil) return;
            if (e.target.closest('.acc-select')) {
                e.stopPropagation();
                return;
            }
            const menuBtn = e.target.closest('.acc-menu-btn');
            const card = e.target.closest('.acc-card');
            if (!card) return;
            const acc = this.byId(card.dataset.id);
            if (!acc) return;
            if (menuBtn) {
                e.stopPropagation();
                const r = menuBtn.getBoundingClientRect();
                this.openMenu(acc, r.left, r.bottom + 4);
            }
        });
        grid.addEventListener('dblclick', (e) => {
            if (Date.now() < this.suppressClickUntil) return;
            if (e.target.closest('.acc-select')) return;
            const card = e.target.closest('.acc-card');
            if (!card) return;
            const acc = this.byId(card.dataset.id);
            if (acc) this.open(acc);
        });
        grid.addEventListener('contextmenu', (e) => {
            if (e.target.closest('.acc-select')) return;
            const card = e.target.closest('.acc-card');
            if (!card) return;
            e.preventDefault();
            const acc = this.byId(card.dataset.id);
            if (acc) this.openMenu(acc, e.clientX, e.clientY);
        });
    },

    bindMarquee(grid) {
        if (this._marqueeEl) this._marqueeEl.remove();
        const box = document.createElement('div');
        box.className = 'acc-marquee';
        box.hidden = true;
        document.body.appendChild(box);
        this._marqueeEl = box;

        let drag = null;
        const clearHits = () => {
            for (const card of $$('#account-grid .acc-card')) {
                card.classList.remove('marquee-hit');
            }
        };
        const reset = () => {
            drag = null;
            box.hidden = true;
            document.body.classList.remove('acc-dragging');
            clearHits();
        };

        grid.addEventListener('pointerdown', (e) => {
            if (e.button !== 0) return;
            if (e.target.closest('.acc-select, .acc-menu-btn, button, input, a')) return;
            drag = { x: e.clientX, y: e.clientY, active: false };
        });
        window.addEventListener('pointermove', (e) => {
            if (!drag) return;
            const dx = e.clientX - drag.x;
            const dy = e.clientY - drag.y;
            if (!drag.active) {
                if (Math.hypot(dx, dy) < 6) return;
                drag.active = true;
                box.hidden = false;
                document.body.classList.add('acc-dragging');
            }
            e.preventDefault();
            const left = Math.min(drag.x, e.clientX);
            const top = Math.min(drag.y, e.clientY);
            const width = Math.abs(dx);
            const height = Math.abs(dy);
            Object.assign(box.style, {
                left: `${left}px`,
                top: `${top}px`,
                width: `${width}px`,
                height: `${height}px`,
            });
            const hits = new Set(this.idsInRect(left, top, left + width, top + height));
            for (const card of $$('#account-grid .acc-card')) {
                card.classList.toggle('marquee-hit', hits.has(card.dataset.id));
            }
        }, { passive: false });
        window.addEventListener('pointerup', (e) => {
            if (!drag) return;
            const active = drag.active;
            const left = Math.min(drag.x, e.clientX);
            const top = Math.min(drag.y, e.clientY);
            const right = Math.max(drag.x, e.clientX);
            const bottom = Math.max(drag.y, e.clientY);
            if (active) e.preventDefault();
            reset();
            if (!active) return;
            const ids = this.idsInRect(left, top, right, bottom);
            if (!ids.length) return;
            for (const id of ids) this.selected.add(id);
            this.applySelection();
            this.suppressClickUntil = Date.now() + 300;
        });
        window.addEventListener('pointercancel', reset);
    },

    idsInRect(left, top, right, bottom) {
        const ids = [];
        for (const card of $$('#account-grid .acc-card')) {
            const r = card.getBoundingClientRect();
            if (r.left >= right || r.right <= left || r.top >= bottom || r.bottom <= top) continue;
            const acc = this.byId(card.dataset.id);
            if (!acc || acc.running || acc.invalid) continue;
            ids.push(acc.id);
        }
        return ids;
    },

    byId(id) {
        return this.accounts.find((a) => a.id === id);
    },

    runtimeKey(acc) {
        return acc.runtime_id || acc.instance || acc.id;
    },

    toggleSelect(id, checked) {
        const acc = this.byId(id);
        if (!acc || acc.running || acc.invalid) {
            const box = $(`#account-grid .acc-check[data-id="${id}"]`);
            if (box) box.checked = false;
            return;
        }
        if (checked) this.selected.add(id);
        else this.selected.delete(id);
        this.applySelection();
    },

    applySelection() {
        for (const card of $$('#account-grid .acc-card')) {
            const on = this.selected.has(card.dataset.id);
            card.classList.toggle('selected', on);
            const box = card.querySelector('.acc-check');
            if (box) box.checked = on;
        }
        this.renderSum();
        this.updateStartButton();
    },

    clearSelection() {
        this.selected.clear();
        this.applySelection();
    },

    updateStartButton() {
        const label = $('#acc-start-label');
        if (!label) return;
        const n = this.selected.size;
        label.textContent = n ? `启动选中 (${n})` : '启动全部';
    },

    filtered() {
        const q = this.query;
        return this.accounts.filter((a) => {
            if (!q) return true;
            return [a.display_name, a.remark, a.nickname, a.alias, a.wxid, a.id]
                .join(' ')
                .toLowerCase()
                .includes(q);
        });
    },

    render() {
        this.renderSum();
        this.renderGrid();
        this.updateStartButton();
        this.ready = true;
    },

    renderSum() {
        const el = $('#acc-sum');
        if (!el) return;
        const total = this.accounts.length;
        if (!total) {
            el.innerHTML = '';
            return;
        }
        const running = this.accounts.filter((a) => a.running).length;
        const invalid = this.accounts.filter((a) => a.invalid).length;
        let html = `<b>${total}</b> 个账号<span class="sep"></span>运行中 <b>${running}</b>`
            + (invalid ? `<span class="sep"></span>失效 <b>${invalid}</b>` : '');
        if (this.selected.size) {
            html += `<span class="sep"></span><span class="acc-selected">已选 <b>${this.selected.size}</b> 个</span>`
                + '<button type="button" class="acc-clear-sel" id="acc-clear-selection">取消选择</button>';
        } else {
            html += '<span class="sep"></span><span class="acc-hint">勾选左上角，或在空白处拖拽框选</span>';
        }
        el.innerHTML = html;
    },

    renderGrid() {
        const list = this.filtered();
        const grid = $('#account-grid');
        const empty = $('#acc-empty');
        $('#acc-empty-text').textContent = this.query
            ? '没有匹配的账号'
            : '还没有账号';

        empty.hidden = list.length !== 0;
        grid.innerHTML = list.map((a) => this.card(a)).join('');
        Icons.mount(grid);
        this.loadAvatars(list);
    },

    loadAvatars(list) {
        for (const a of list) {
            if (!a.avatar_ver) continue;
            const key = `${a.id}:${a.avatar_ver}`;
            const hit = this.avatars.get(key);
            if (hit) {
                this.applyAvatar(a.id, hit);
                continue;
            }
            if (this.avatarPending.has(key)) continue;
            this.avatarPending.add(key);
            api.accountAvatar(a.id)
                .then((p) => {
                    if (!p || !p.data) return;
                    this.avatars.set(key, p.data);
                    this.applyAvatar(a.id, p.data);
                })
                .catch(() => {})
                .finally(() => this.avatarPending.delete(key));
        }
    },

    applyAvatar(id, url) {
        const nodes = $$('#account-grid .acc-avatar');
        for (const box of nodes) {
            if (box.dataset.avatarId !== id) continue;
            let img = box.querySelector('img');
            if (!img) {
                img = document.createElement('img');
                box.appendChild(img);
            }
            if (img.getAttribute('src') !== url) img.src = url;
            const initial = box.querySelector('.acc-initial');
            if (initial) initial.style.display = 'none';
        }
    },

    card(a) {
        const ordinal = (a.id.match(/^Weixi(.+)\.exe$/i) || [])[1] || '';
        const friendly = a.remark || a.nickname;
        const suffix = (a.wxid || '').replace(/^wxid_/i, '').slice(-4).toUpperCase();
        const sub = a.invalid
            ? '程序已失效'
            : (a.alias || (a.running ? '运行中' : '点击登录'));
        const name = friendly
            || (ordinal ? `账号 ${ordinal}` : (suffix ? `微信账号 ${suffix}` : '未登录账号'));
        const initial = a.invalid ? '?' : (friendly ? (friendly.trim()[0] || '?').toUpperCase() : '?');
        const avatar = a.avatar_ver ? this.avatars.get(`${a.id}:${a.avatar_ver}`) : null;
        const badge = a.focused
            ? '<span class="acc-badge">当前登录</span>'
            : (a.running ? '<span class="acc-badge" style="color:var(--amber)">运行中</span>' : '');

        const tags = [];
        if (a.running) tags.push('<span class="chip green">在线</span>');
        if (a.hidden) tags.push('<span class="chip">已隐藏</span>');
        if (a.invalid) tags.push('<span class="chip red">已失效</span>');

        const idLine = a.wxid || (a.invalid ? '程序文件已丢失' : '未绑定微信号');
        const title = a.invalid
            ? `账号程序文件已丢失，请清理该账号\n${esc(idLine)}`
            : (a.running
                ? `双击切换到该账号窗口\n${esc(idLine)}`
                : `双击启动并登录该账号\n${esc(idLine)}`);
        const checked = this.selected.has(a.id);
        const locked = a.running || a.invalid;
        const checkTitle = a.running ? '账号正在运行' : (a.invalid ? '账号已失效' : '选择该账号');

        return `
        <div class="acc-card ${a.invalid ? 'invalid' : ''} ${a.focused ? 'focused' : ''} ${checked ? 'selected' : ''}" data-id="${esc(a.id)}"
             title="${title}">
            <label class="acc-select ${locked ? 'disabled' : ''}" title="${checkTitle}">
                <input type="checkbox" class="acc-check" data-id="${esc(a.id)}" aria-label="${checkTitle}"
                    ${checked ? 'checked' : ''} ${locked ? 'disabled' : ''} />
            </label>
            ${badge}
            <div class="acc-avatar" data-avatar-id="${esc(a.id)}" data-avatar-ver="${a.avatar_ver || 0}">
                <span class="acc-initial" ${avatar ? 'style="display:none"' : ''}>${esc(initial)}</span>
                ${avatar ? `<img src="${avatar}" alt="" />` : ''}
                ${a.running ? '<span class="acc-live"></span>' : ''}
            </div>
            <div class="acc-name">${esc(name)}</div>
            <div class="acc-lines">
                <div class="acc-line">${esc(sub)}</div>
                <div class="acc-line id">${esc(idLine)}</div>
            </div>
            <div class="acc-foot">
                <div class="acc-tags">${tags.join('')}</div>
                <button class="acc-menu-btn" data-icon="more" title="更多操作"></button>
            </div>
        </div>`;
    },

    openMenu(acc, x, y) {
        const items = [];
        if (acc.running) {
            items.push({ label: '切换到该账号窗口', icon: 'link', onClick: () => this.open(acc) });
            items.push({ label: '退出该账号', icon: 'power', danger: true, onClick: () => this.quit(acc) });
        } else {
            items.push({
                label: '启动并登录该账号',
                icon: 'play',
                onClick: () => this.open(acc),
            });
        }
        items.push({ label: '编辑备注', icon: 'edit', onClick: () => this.editRemark(acc) });
        items.push({ label: acc.hidden ? '取消隐藏' : '隐藏账号', icon: 'shield', onClick: () => this.toggleHidden(acc) });
        items.push({ type: 'sep' });
        items.push({
            label: '删除账号',
            icon: 'trash',
            danger: true,
            onClick: () => this.deleteAccount(acc),
        });
        CtxMenu.show(items, x, y);
    },

    async open(acc) {
        if (acc.invalid) {
            toast('该账号的程序文件已丢失，请先删除后重新创建', 'err');
            return;
        }
        if (acc.running) {
            const ok = await api.switchWindow(this.runtimeKey(acc));
            if (!ok) toast('窗口未响应，可能已最小化到托盘', 'err');
            return;
        }
        const n = await run(
            () => api.loginAccounts([acc.id]),
            (r) => `已打开登录窗口（${r} 个），请扫码登录`);
        if (n !== undefined) App.refreshAccounts();
    },

    async startAll() {
        const hasSelection = this.selected.size > 0;
        const source = hasSelection
            ? this.accounts.filter((a) => this.selected.has(a.id))
            : this.accounts;
        const ids = source
            .filter((a) => !a.invalid && !a.running)
            .map((a) => a.id);
        if (!ids.length) {
            toast(hasSelection ? '选中的账号都已运行或不可用' : '没有待启动的账号');
            return;
        }
        const title = hasSelection ? '启动选中账号' : '启动全部账号';
        const scope = hasSelection ? `选中的 ${ids.length} 个` : `${ids.length} 个`;
        const ok = await confirmBox(title, `将依次启动 ${scope}账号并打开登录窗。`);
        if (!ok) return;
        const n = await run(
            () => api.loginAccounts(ids),
            (r) => `已打开 ${r} 个登录窗口，请扫码登录`);
        if (n !== undefined) {
            this.clearSelection();
            App.refreshAccounts();
        }
    },

    async quit(acc) {
        const ok = await api.quitAccount(this.runtimeKey(acc));
        toast(ok ? '已退出该账号' : '退出失败，进程可能已结束', ok ? 'ok' : 'err');
        App.refreshAccounts();
    },

    async editRemark(acc) {
        const val = await promptBox('编辑备注', acc.remark || '', '例如：工作号 / 客服 02');
        if (val === null) return;
        await run(() => api.updateAccount(acc.id, { remark: val }), '备注已保存');
        App.refreshAccounts();
    },

    async toggleHidden(acc) {
        await run(() => api.updateAccount(acc.id, { hidden: !acc.hidden }), acc.hidden ? '已取消隐藏' : '已隐藏');
        App.refreshAccounts();
    },

    async deleteAccount(acc) {
        if (acc.running) {
            toast('请先退出该账号，再删除', 'err');
            return;
        }
        const ok = await confirmBox('删除账号', `将从列表移除「${acc.display_name}」；独立运行程序会一并清理，微信聊天数据不会删除。`);
        if (!ok) return;
        await run(async () => {
            if (acc.instance) await api.deleteCoexist([acc.instance]);
            if (acc.id !== acc.instance) await api.deleteAccount(acc.id);
        }, '已从列表移除');
        App.refreshAccounts();
    },
};
