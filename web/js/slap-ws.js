/**
 * SLAP Native WebSocket Client (zero external dependencies)
 */
class SlapSocket {
    constructor() {
        this.handlers = {};
        this.ws = null;
        this.retryMs = 500;
        this.connected = false;
        this.connect();
    }

    on(event, fn) {
        if (!this.handlers[event]) this.handlers[event] = [];
        this.handlers[event].push(fn);
        return this;
    }

    _fire(event, data) {
        const list = this.handlers[event] || [];
        for (const fn of list) {
            try { fn(data); } catch (e) { console.error("WS handler error:", event, e); }
        }
    }

    emit(event, data) {
        if (this.ws && this.ws.readyState === WebSocket.OPEN) {
            this.ws.send(JSON.stringify({ event, data: data || {} }));
        }
    }

    connect() {
        const proto = window.location.protocol === "https:" ? "wss:" : "ws:";
        const url = `${proto}//${window.location.host}/ws`;
        try {
            this.ws = new WebSocket(url);
        } catch (e) {
            this._scheduleReconnect();
            return;
        }

        this.ws.onopen = () => {
            this.connected = true;
            this.retryMs = 500;
            this._fire("connect", {});
        };

        this.ws.onclose = () => {
            if (this.connected) {
                this.connected = false;
                this._fire("disconnect", {});
            }
            this._scheduleReconnect();
        };

        this.ws.onerror = () => {
            try { this.ws.close(); } catch (_) {}
        };

        this.ws.onmessage = (msg) => {
            try {
                const payload = JSON.parse(msg.data);
                if (payload && payload.event) {
                    this._fire(payload.event, payload.data);
                }
            } catch (e) {
                console.error("WS parse error:", e);
            }
        };
    }

    _scheduleReconnect() {
        const delay = this.retryMs;
        this.retryMs = Math.min(this.retryMs * 1.5, 5000);
        setTimeout(() => this.connect(), delay);
    }
}

window.SlapSocket = SlapSocket;
