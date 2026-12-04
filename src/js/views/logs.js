/* ============================================================
   logs.js —— 日志页：尾部读取 + 级别高亮 + 未读角标
   ============================================================ */
const LogsView = {
    lastCount: 0,

    async load(scrollBottom = true) {
        const lines = parseInt($('#log-lines').value, 10) || 500;
        let text = '';
        try {
            text = await api.readLog(lines);
        } catch (e) {
            text = `读取日志失败：${e}`;
        }
        const body = $('#log-body');
        const atBottom = scrollBottom || body.scrollTop + body.clientHeight >= body.scrollHeight - 40;
        body.innerHTML = text
            ? text.split('\n').map((line) => {
                const cls = /\[ERROR\]|\[FATAL\]/.test(line) ? 'lv-err'
                    : /\[WARN\]/.test(line) ? 'lv-warn'
                        : /\[INFO\]/.test(line) ? 'lv-info' : '';
                return cls ? `<span class="${cls}">${esc(line)}</span>` : esc(line);
            }).join('\n')
            : '（暂无日志）';
        if (atBottom) body.scrollTop = body.scrollHeight;
        this.lastCount = text ? text.split('\n').length : 0;
    },

    /** 侧栏「日志」角标：最近 200 行里的告警/错误条数 */
    async updateBadge() {
        let text = '';
        try {
            text = await api.readLog(200);
        } catch (e) {
            return 0;
        }
        const n = text.split('\n').filter((l) => /\[WARN\]|\[ERROR\]|\[FATAL\]/.test(l)).length;
        const badge = $('#log-badge');
        badge.hidden = n === 0;
        badge.textContent = n > 99 ? '99+' : String(n);
        return n;
    },

    bind() {
        $('#log-refresh').onclick = () => this.load(true);
        $('#log-lines').onchange = () => this.load(true);
        $('#log-dir').onclick = () => api.openLogDir();
    },
};
