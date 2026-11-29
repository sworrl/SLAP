(function () {
    const errors = [];
    window.__slapErrors = errors;
    const origError = console.error.bind(console);
    console.error = function (...args) {
        try {
            errors.push(args.map(a => (typeof a === "string" ? a : JSON.stringify(a))).join(" ").slice(0, 260));
            if (errors.length > 30) errors.shift();
        } catch (_) {}
        origError(...args);
    };
    window.addEventListener("error", (ev) => {
        errors.push(`Error: ${ev.message || "unknown"} (${ev.filename || ""}:${ev.lineno || 0})`);
        if (errors.length > 30) errors.shift();
    });
    window.addEventListener("unhandledrejection", (ev) => {
        errors.push(`Promise rejection: ${String(ev.reason || "unknown").slice(0, 200)}`);
        if (errors.length > 30) errors.shift();
    });

    // PWA Service Worker + Install Prompt
    let deferredInstallPrompt = null;
    if ("serviceWorker" in navigator) {
        const regSw = () => navigator.serviceWorker.register("/sw.js", { scope: "/" }).catch(() => {});
        if (document.readyState === "complete") regSw();
        else window.addEventListener("load", regSw);
    }
    window.addEventListener("beforeinstallprompt", (e) => {
        e.preventDefault();
        deferredInstallPrompt = e;
        const btn = document.getElementById("pwaInstallBtn");
        if (btn) btn.textContent = "Install Phone App (Ready)";
    });

    window.triggerPwaInstall = async function () {
        if (deferredInstallPrompt) {
            deferredInstallPrompt.prompt();
            await deferredInstallPrompt.userChoice.catch(() => {});
            deferredInstallPrompt = null;
            return true;
        }
        const isIos = /iPad|iPhone|iPod/.test(navigator.userAgent);
        alert(
            isIos
                ? "On iPhone/iPad Safari: tap the Share button at the bottom, then choose Add to Home Screen."
                : "In Chrome/Edge menu, tap Install App or Add to Home Screen (Note: some browsers require HTTPS or localhost for auto-install prompt, bookmark /remote otherwise)."
        );
        return false;
    };

    // Crisp diagnostic + UI snapshot generator (works 100% offline & zero external libs)
    async function captureScreenshotDataUrl(stateObj, teamsObj) {
        const isMobile = window.innerWidth <= 768;
        const w = isMobile ? 540 : 960;
        const h = isMobile ? 760 : 540;

        // Try live SVG foreignObject render first if same-origin allows it untainted
        try {
            const c1 = document.createElement("canvas");
            c1.width = w;
            c1.height = h;
            const c1ctx = c1.getContext("2d");
            const clone = document.documentElement.cloneNode(true);
            clone.querySelectorAll("script, #slapIssueModal").forEach(n => n.remove());
            const xml = new XMLSerializer().serializeToString(clone);
            const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${w}" height="${h}"><foreignObject width="100%" height="100%">${xml}</foreignObject></svg>`;
            const blob = new Blob([svg], { type: "image/svg+xml;charset=utf-8" });
            const url = URL.createObjectURL(blob);
            const img = await new Promise((res, rej) => {
                const i = new Image();
                i.onload = () => res(i);
                i.onerror = rej;
                i.src = url;
            });
            c1ctx.drawImage(img, 0, 0, w, h);
            URL.revokeObjectURL(url);
            return c1.toDataURL("image/png");
        } catch (_) {
            // Fresh untainted canvas so foreignObject taint can never leak into fallback export
            const fb = document.createElement("canvas");
            fb.width = w;
            fb.height = h;
            const fctx = fb.getContext("2d");
            const grad = fctx.createLinearGradient(0, 0, 0, h);
            grad.addColorStop(0, "#0a1f3a");
            grad.addColorStop(1, "#030b17");
            fctx.fillStyle = grad;
            fctx.fillRect(0, 0, w, h);

            fctx.strokeStyle = "rgba(125, 211, 252, 0.5)";
            fctx.lineWidth = 3;
            fctx.strokeRect(18, 18, w - 36, h - 36);

            fctx.fillStyle = "#ffffff";
            fctx.font = "bold 28px Segoe UI, sans-serif";
            fctx.fillText("SLAP v3.3 Visual Diagnostic Snapshot", 38, 68);

            fctx.fillStyle = "#7dd3fc";
            fctx.font = "16px monospace";
            fctx.fillText(`URL: ${window.location.href}`, 38, 102);
            fctx.fillText(`Viewport: ${window.innerWidth}x${window.innerHeight} | ${new Date().toISOString()}`, 38, 128);

            const g = (stateObj && stateObj.game) || {};
            const hName = (teamsObj && teamsObj.home && teamsObj.home.name) || g.home_name || "HOME";
            const aName = (teamsObj && teamsObj.away && teamsObj.away.name) || g.away_name || "AWAY";

            fctx.fillStyle = "rgba(15, 38, 68, 0.88)";
            fctx.fillRect(38, 152, w - 76, 120);
            fctx.fillStyle = "#fde047";
            fctx.font = "bold 20px sans-serif";
            fctx.fillText(`${hName} ${g.home ?? 0}  -  ${g.away ?? 0} ${aName}`, 56, 196);
            fctx.fillStyle = "#e0f2fe";
            fctx.font = "17px monospace";
            fctx.fillText(
                `Period ${g.period || "1"} | Clock ${g.clock_tenths || g.clock || "--"} | SOG ${g.home_shots ?? 0}-${g.away_shots ?? 0}`,
                56,
                232
            );
            fctx.fillText(
                `Serial:${!!stateObj?.serial_connected} Replay:${!!stateObj?.replay_active} Sim:${!!stateObj?.simulator_running} Bug:${stateObj?.bug_visible !== false}`,
                56,
                258
            );

            fctx.fillStyle = "#fda4af";
            fctx.font = "bold 17px sans-serif";
            fctx.fillText(`Recent Console Errors (${errors.length}):`, 38, 308);
            fctx.fillStyle = "#f8fafc";
            fctx.font = "14px monospace";
            const showErrs = errors.length ? errors.slice(-8) : ["No browser console errors recorded."];
            showErrs.forEach((line, idx) => {
                fctx.fillText(line.slice(0, isMobile ? 54 : 94), 38, 336 + idx * 22);
            });
            return fb.toDataURL("image/png");
        }
    }

    let currentShotDataUrl = null;
    let currentTrigger = "manual";

    function ensureModal() {
        let modal = document.getElementById("slapIssueModal");
        if (modal) return modal;
        modal = document.createElement("div");
        modal.id = "slapIssueModal";
        modal.style.cssText =
            "position:fixed;inset:0;z-index:200;display:none;align-items:center;justify-content:center;padding:14px;background:rgba(2,8,20,0.82);backdrop-filter:blur(10px);";
        modal.innerHTML = `
            <div style="width:100%;max-width:480px;max-height:92vh;overflow:auto;border-radius:18px;padding:16px;background:linear-gradient(160deg,rgba(255,255,255,0.2),rgba(10,30,58,0.94));border:1px solid rgba(186,230,253,0.45);color:#f8fafc;font-family:inherit;box-shadow:0 24px 60px rgba(0,0,0,0.7);">
                <div style="display:flex;justify-content:space-between;align-items:center;margin-bottom:10px;">
                    <strong style="font-size:0.9rem;letter-spacing:0.06em;text-transform:uppercase;color:#e0f2fe;">Report SLAP Issue</strong>
                    <button id="irCloseBtn" type="button" style="padding:5px 11px;border-radius:9px;border:1px solid rgba(255,255,255,0.3);background:rgba(15,23,42,0.8);color:#fff;font-weight:800;cursor:pointer;">Close</button>
                </div>
                <div style="font-size:0.75rem;color:#7dd3fc;margin-bottom:8px;" id="irTriggerLabel">Auto-captured screenshot + system/MP-70/USB/OBS diagnostics.</div>
                <div style="border-radius:10px;overflow:hidden;border:1px solid rgba(255,255,255,0.24);background:#020812;margin-bottom:8px;text-align:center;">
                    <img id="irShotImg" alt="Captured Screenshot" style="max-width:100%;max-height:175px;object-fit:contain;display:inline-block;">
                </div>
                <div style="display:flex;gap:6px;flex-wrap:wrap;margin-bottom:10px;">
                    <button id="irRetakeBtn" type="button" style="padding:6px 10px;border-radius:9px;border:1px solid rgba(255,255,255,0.28);background:rgba(15,23,42,0.75);color:#e0f2fe;font-size:0.74rem;font-weight:800;cursor:pointer;">Retake Snapshot</button>
                    <button id="irDisplayGrabBtn" type="button" style="padding:6px 10px;border-radius:9px;border:1px solid rgba(125,211,252,0.5);background:rgba(2,132,199,0.55);color:#fff;font-size:0.74rem;font-weight:800;cursor:pointer;">Grab Live Screen</button>
                    <a id="irDownloadPng" download="slap-screenshot.png" style="padding:6px 10px;border-radius:9px;border:1px solid rgba(255,255,255,0.28);background:rgba(15,23,42,0.75);color:#bae6fd;font-size:0.74rem;font-weight:800;text-decoration:none;">Download PNG</a>
                </div>
                <label style="display:block;font-size:0.68rem;font-weight:800;text-transform:uppercase;color:#bae6fd;margin-bottom:4px;">Issue Summary</label>
                <input id="irTitle" value="" placeholder="Short summary (e.g. Scorebug not updating from COM3)" style="width:100%;padding:9px 10px;border-radius:10px;border:1px solid rgba(255,255,255,0.24);background:rgba(4,14,28,0.8);color:#fff;font-size:0.84rem;margin-bottom:8px;">
                <label style="display:block;font-size:0.68rem;font-weight:800;text-transform:uppercase;color:#bae6fd;margin-bottom:4px;">Details / Steps to Reproduce</label>
                <textarea id="irDesc" rows="3" placeholder="What happened, and what did you expect?" style="width:100%;padding:9px 10px;border-radius:10px;border:1px solid rgba(255,255,255,0.24);background:rgba(4,14,28,0.8);color:#fff;font-size:0.84rem;margin-bottom:10px;"></textarea>
                <button id="irSubmitBtn" type="button" style="width:100%;padding:11px;border-radius:12px;border:1px solid rgba(254,205,211,0.8);background:linear-gradient(180deg,#fda4af 0%,#e11d48 50%,#9f1239 100%);color:#fff;font-size:0.86rem;font-weight:900;cursor:pointer;">Submit Verbose Report + Screenshot</button>
                <div id="irResultBox" style="margin-top:10px;font-size:0.77rem;line-height:1.45;color:#bae6fd;display:none;"></div>
            </div>
        `;
        document.body.appendChild(modal);

        modal.addEventListener("click", (e) => {
            if (e.target === modal) modal.style.display = "none";
        });
        document.getElementById("irCloseBtn").onclick = () => { modal.style.display = "none"; };

        if (!navigator.mediaDevices || !navigator.mediaDevices.getDisplayMedia) {
            document.getElementById("irDisplayGrabBtn").style.display = "none";
        }

        document.getElementById("irRetakeBtn").onclick = async () => {
            currentShotDataUrl = await captureScreenshotDataUrl(window.latestState, window.latestTeams);
            document.getElementById("irShotImg").src = currentShotDataUrl;
            document.getElementById("irDownloadPng").href = currentShotDataUrl;
        };

        document.getElementById("irDisplayGrabBtn").onclick = async () => {
            try {
                const stream = await navigator.mediaDevices.getDisplayMedia({ video: true });
                const track = stream.getVideoTracks()[0];
                const video = document.createElement("video");
                video.srcObject = stream;
                await video.play();
                const c = document.createElement("canvas");
                c.width = video.videoWidth || 1280;
                c.height = video.videoHeight || 720;
                c.getContext("2d").drawImage(video, 0, 0, c.width, c.height);
                track.stop();
                currentShotDataUrl = c.toDataURL("image/png");
                document.getElementById("irShotImg").src = currentShotDataUrl;
                document.getElementById("irDownloadPng").href = currentShotDataUrl;
            } catch (_) {}
        };

        document.getElementById("irSubmitBtn").onclick = async () => {
            const btn = document.getElementById("irSubmitBtn");
            const resBox = document.getElementById("irResultBox");
            btn.disabled = true;
            btn.textContent = "Collecting Diagnostics & Submitting...";
            try {
                const resp = await fetch("/api/system/report-issue", {
                    method: "POST",
                    headers: { "Content-Type": "application/json" },
                    body: JSON.stringify({
                        title: document.getElementById("irTitle").value || "SLAP Bug Report",
                        description: document.getElementById("irDesc").value || "",
                        trigger: currentTrigger,
                        page_url: window.location.href,
                        user_agent: navigator.userAgent,
                        viewport: `${window.innerWidth}x${window.innerHeight}`,
                        console_errors: errors,
                        screenshot_data_url: currentShotDataUrl
                    })
                });
                const data = await resp.json();
                resBox.style.display = "block";
                if (data.submitted && data.issue_url) {
                    resBox.innerHTML = `Created GitHub Issue: <a href="${data.issue_url}" target="_blank" style="color:#6ee7b7;font-weight:900;">${data.issue_url}</a><br>Saved bundle: <code>${data.saved_dir}</code>`;
                } else {
                    resBox.innerHTML = `Saved full diagnostics + screenshot to <code>${data.saved_dir || "local data dir"}</code>.<br><div style="display:flex;gap:8px;flex-wrap:wrap;margin-top:8px;"><a href="${data.prefill_url}" target="_blank" style="padding:7px 12px;border-radius:9px;background:#0ea5e9;color:#fff;font-weight:900;text-decoration:none;">Open Pre-Filled GitHub Issue</a><button id="irCopyMdBtn" type="button" style="padding:7px 12px;border-radius:9px;border:1px solid rgba(255,255,255,0.3);background:#0f172a;color:#e0f2fe;font-weight:800;cursor:pointer;">Copy Markdown</button></div>`;
                    document.getElementById("irCopyMdBtn").onclick = () => {
                        navigator.clipboard?.writeText(data.report_markdown || "");
                    };
                }
            } catch (e) {
                resBox.style.display = "block";
                resBox.textContent = "Failed submitting report: " + e.message;
            } finally {
                btn.disabled = false;
                btn.textContent = "Submit Verbose Report + Screenshot";
            }
        };

        return modal;
    }

    window.openSlapIssueModal = async function (trigger = "manual") {
        currentTrigger = trigger;
        const modal = ensureModal();
        currentShotDataUrl = await captureScreenshotDataUrl(window.latestState, window.latestTeams);
        document.getElementById("irShotImg").src = currentShotDataUrl;
        document.getElementById("irDownloadPng").href = currentShotDataUrl;
        document.getElementById("irTriggerLabel").textContent =
            trigger === "shake"
                ? "Shake detected: auto-captured screenshot + full diagnostics ready."
                : "Auto-captured screenshot + USB/OBS/MP-70 diagnostics ready.";
        document.getElementById("irResultBox").style.display = "none";
        modal.style.display = "flex";
    };

    // Shake-to-Report Detector (DeviceMotion spike detector)
    let lastSpike = 0;
    let spikeCount = 0;
    let lastTrigger = 0;
    function onDeviceMotion(ev) {
        const acc = ev.acceleration || ev.accelerationIncludingGravity;
        if (!acc) return;
        const mag = Math.sqrt((acc.x || 0) ** 2 + (acc.y || 0) ** 2 + (acc.z || 0) ** 2);
        const threshold = ev.acceleration ? 16 : 24;
        if (mag > threshold) {
            const now = Date.now();
            if (now - lastSpike < 900) spikeCount += 1;
            else spikeCount = 1;
            lastSpike = now;
            if (spikeCount >= 2 && now - lastTrigger > 4500) {
                lastTrigger = now;
                spikeCount = 0;
                try { if (navigator.vibrate) navigator.vibrate([40, 30, 60]); } catch (_) {}
                window.openSlapIssueModal("shake");
            }
        }
    }
    window.addEventListener("devicemotion", onDeviceMotion);

    window.requestShakePermission = async function () {
        if (typeof DeviceMotionEvent !== "undefined" && typeof DeviceMotionEvent.requestPermission === "function") {
            const perm = await DeviceMotionEvent.requestPermission().catch(() => "denied");
            return perm === "granted";
        }
        return true;
    };
})();
