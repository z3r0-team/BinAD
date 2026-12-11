(() => {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const dialog = window.__TAURI__.dialog;
  const opener = window.__TAURI__.opener;

  const SUPPORT_URL = "https://sociabuzz.com/biinyourbae/tribe";
  const DISCORD_HANDLE = "@biinyourbae";
  const IS_MAC = /Macintosh|Mac OS X/i.test(navigator.userAgent);
  const IS_ANDROID = /Android/i.test(navigator.userAgent);
  const MOD_KEY = IS_MAC ? "Cmd" : "Ctrl";
  const FILE_MANAGER = IS_MAC ? "Finder" : (IS_ANDROID ? "Downloads" : "Explorer");
  const exportedAndroidPaths = new Set();

  const state = {
    settings: {
      output_dir: "",
      default_format: "mp3_320",
      concurrency: 2,
      normalize_volume: false,
      trim_silence: false,
      sample_rate: "original",
      duplicate_mode: "rename",
      filename_template: "artist_title",
      glass_mode: "clear",
      theme_mode: "auto",
      clipboard_watch: false,
      minimize_to_tray: false,
      prefer_opus: false,
    },
    selectedFormat: "mp3_320",
    detectedLinks: [],
    previewCache: new Map(),
    jobs: [],
    expandedJobs: new Set(),
    filter: "all",
    search: "",
    // Floating Now Playing Dock state
    nowPlaying: null, // { id, path, title, subtitle, artworkUrl, ambientRgb, waveform, duration, format, lufs, truePeakDb }
    isPlaying: false,
    clipMode: false,
    clipStart: 0,
    clipEnd: 10,
    clipFormat: "mp3_320",
    clipPreviewEnd: null,
    muted: false,
    volume: 0.9,
    // Drag-to-reorder state
    dragJobId: null,
    // Clipboard watcher
    lastClipboardChecked: "",
    pendingClipboardText: "",
    // Window maximized / minimized tracking
    isMaximized: false,
    wasMinimized: false,
  };

  // DOM References
  const windowFrame = document.getElementById("window-frame");
  const titlebar = document.getElementById("titlebar");
  const spriteHost = document.getElementById("sprite-host");
  const urlInput = document.getElementById("url-input");
  const detectedStrip = document.getElementById("detected-strip");
  const linkPreviewStrip = document.getElementById("link-preview-strip");
  const btnPaste = document.getElementById("btn-paste");
  const btnImportTxt = document.getElementById("btn-import-txt");
  const btnClearInput = document.getElementById("btn-clear-input");
  const btnDownload = document.getElementById("btn-download");
  const btnDownloadLabel = document.getElementById("btn-download-label");
  const formatSegmented = document.getElementById("format-segmented");
  const formatIndicator = document.getElementById("format-indicator");
  const segButtons = Array.from(formatSegmented.querySelectorAll(".seg-btn"));
  const filterTabs = document.getElementById("filter-tabs");
  const tabIndicator = document.getElementById("tab-indicator");
  const tabButtons = Array.from(filterTabs.querySelectorAll(".tab-btn"));
  const queueSearch = document.getElementById("queue-search");
  const queueList = document.getElementById("queue-list");
  const emptyState = document.getElementById("empty-state");
  const outputDirLabel = document.getElementById("output-dir-label");
  const btnChooseDir = document.getElementById("btn-choose-dir");
  const btnOpenDir = document.getElementById("btn-open-dir");
  const btnSettings = document.getElementById("btn-settings");
  const settingsPopover = document.getElementById("settings-popover");
  const btnCancelAll = document.getElementById("btn-cancel-all");
  const btnRetryFailed = document.getElementById("btn-retry-failed");
  const btnCopyFailed = document.getElementById("btn-copy-failed");
  const btnOpenFailed = document.getElementById("btn-open-failed");
  const btnClearFinished = document.getElementById("btn-clear-finished");
  const btnTheme = document.getElementById("btn-theme");
  const iconMoon = document.getElementById("icon-moon");
  const iconSun = document.getElementById("icon-sun");
  const btnCopyDiscord = document.getElementById("btn-copy-discord");
  const btnSupport = document.getElementById("btn-support");
  const dropOverlay = document.getElementById("drop-overlay");
  const toastEl = document.getElementById("toast");
  const previewAudio = document.getElementById("preview-audio");
  const clipBanner = document.getElementById("clipboard-banner");
  const clipBannerText = document.getElementById("clip-banner-text");
  const btnClipAdd = document.getElementById("btn-clip-add");
  const btnClipDismiss = document.getElementById("btn-clip-dismiss");
  const contextMenu = document.getElementById("context-menu");

  // Live Batch Summary elements
  const batchSummary = document.getElementById("batch-summary");
  const batchSummaryLabel = document.getElementById("batch-summary-label");
  const batchSummarySpeed = document.getElementById("batch-summary-speed");
  const batchSummaryEta = document.getElementById("batch-summary-eta");
  const batchSummaryPct = document.getElementById("batch-summary-pct");
  const batchFill = document.getElementById("batch-fill");

  // Floating Player Dock elements
  const playerDock = document.getElementById("player-dock");
  const dockGlow = document.getElementById("dock-glow");
  const dockArt = document.getElementById("dock-art");
  const dockTitle = document.getElementById("dock-title");
  const dockSub = document.getElementById("dock-sub");
  const dockWaveWrap = document.getElementById("dock-wave-wrap");
  const dockWaveCanvas = document.getElementById("dock-wave-canvas");
  const dockWaveTip = document.getElementById("dock-wave-tip");
  const dockCur = document.getElementById("dock-cur");
  const dockDur = document.getElementById("dock-dur");
  const dockPrev = document.getElementById("dock-prev");
  const dockPlay = document.getElementById("dock-play");
  const dockIcoPlay = document.getElementById("dock-ico-play");
  const dockIcoPause = document.getElementById("dock-ico-pause");
  const dockNext = document.getElementById("dock-next");
  const dockClipToggle = document.getElementById("dock-clip-toggle");
  const dockMute = document.getElementById("dock-mute");
  const dockIcoVol = document.getElementById("dock-ico-vol");
  const dockIcoMuted = document.getElementById("dock-ico-muted");
  const dockVolume = document.getElementById("dock-volume");
  const dockClose = document.getElementById("dock-close");
  const dockClipBar = document.getElementById("dock-clip-bar");
  const clipRangeText = document.getElementById("clip-range-text");
  const clipLenText = document.getElementById("clip-len-text");
  const btnPreviewClip = document.getElementById("btn-preview-clip");
  const btnExportClip = document.getElementById("btn-export-clip");

  // Window control elements
  const winControls = document.getElementById("win-controls");
  const winSep = document.getElementById("win-sep");
  const winMin = document.getElementById("win-min");
  const winMax = document.getElementById("win-max");
  const winClose = document.getElementById("win-close");
  const macControls = document.getElementById("mac-controls");
  const macClose = document.getElementById("mac-close");
  const macMin = document.getElementById("mac-min");
  const macMax = document.getElementById("mac-max");
  const iconMax = document.getElementById("icon-max");
  const iconRestore = document.getElementById("icon-restore");

  // Extra UI triggers
  const btnDontTouch = document.getElementById("btn-dont-touch");
  const sfxAudio = document.getElementById("sfx-audio");
  const secretModal = document.getElementById("secret-modal");
  const btnSecretClose = document.getElementById("btn-secret-close");

  // Settings controls
  const optNormalize = document.getElementById("opt-normalize");
  const optTrimSilence = document.getElementById("opt-trim-silence");
  const optPreferOpus = document.getElementById("opt-prefer-opus");
  const optClipboard = document.getElementById("opt-clipboard");
  const optTray = document.getElementById("opt-tray");

  // Track rendered structural signature per card so active updates NEVER rebuild DOM!
  const cardSignatures = new Map();

  // Optional Web Audio API Analyser for subtle audio-reactive ambient glow (0% idle CPU when paused)
  let audioCtx = null;
  let analyser = null;
  let analyserData = null;
  let waveRafId = null;

  function ensureAudioAnalyser() {
    if (audioCtx) return;
    try {
      const AC = window.AudioContext || window.webkitAudioContext;
      if (!AC) return;
      audioCtx = new AC();
      const src = audioCtx.createMediaElementSource(previewAudio);
      analyser = audioCtx.createAnalyser();
      analyser.fftSize = 64;
      analyser.smoothingTimeConstant = 0.82;
      src.connect(analyser);
      analyser.connect(audioCtx.destination);
      analyserData = new Uint8Array(analyser.frequencyBinCount);
    } catch {
      audioCtx = null;
      analyser = null;
    }
  }

  // Toast
  let toastTimer = null;
  function showToast(msg) {
    toastEl.textContent = msg;
    toastEl.classList.remove("hidden");
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => toastEl.classList.add("hidden"), 2500);
  }

  async function loadIconSprite() {
    try {
      const resp = await fetch("icons/sprite.svg");
      if (resp.ok) {
        spriteHost.innerHTML = await resp.text();
      }
    } catch {}
  }

  // Theme & Glass Opacity Engine (Live Windows OS Sync)
  const osDarkMedia = window.matchMedia("(prefers-color-scheme: dark)");

  function resolveEffectiveDark() {
    const mode = state.settings.theme_mode || "auto";
    if (mode === "dark") return true;
    if (mode === "light") return false;
    return osDarkMedia.matches;
  }

  function applyAppearance(notifyNative = true) {
    const dark = resolveEffectiveDark();
    const glass = state.settings.glass_mode || "clear";
    document.documentElement.setAttribute("data-theme", dark ? "dark" : "light");
    document.documentElement.setAttribute("data-glass", glass);
    iconMoon.classList.toggle("hidden", dark);
    iconSun.classList.toggle("hidden", !dark);
    if (notifyNative) {
      invoke("apply_window_appearance", { dark, glassMode: glass }).catch(() => {});
    }
    if (state.nowPlaying) {
      drawDockWaveform();
    }
  }

  osDarkMedia.addEventListener("change", () => {
    if ((state.settings.theme_mode || "auto") === "auto") {
      applyAppearance(true);
    }
  });

  // Sliding Segmented Indicators
  function moveSlidingIndicator(container, indicator, activeBtn) {
    if (!container || !indicator || !activeBtn) return;
    const cRect = container.getBoundingClientRect();
    const bRect = activeBtn.getBoundingClientRect();
    if (bRect.width === 0) return;
    const offset = bRect.left - cRect.left;
    indicator.style.width = `${bRect.width}px`;
    indicator.style.transform = `translateX(${offset}px)`;
  }

  function syncIndicators() {
    moveSlidingIndicator(formatSegmented, formatIndicator, formatSegmented.querySelector(".seg-btn.active"));
    moveSlidingIndicator(filterTabs, tabIndicator, filterTabs.querySelector(".tab-btn.active"));
  }

  // Formatters
  function shortenPath(fullPath) {
    if (IS_ANDROID) return "Download/BaD";
    const sep = IS_MAC ? "/" : "\\";
    if (!fullPath) return `Documents${sep}BaD`;
    const parts = fullPath.split(/[\\/]+/).filter(Boolean);
    if (parts.length <= 2) return fullPath;
    return parts.slice(-2).join(sep);
  }

  function formatLabel(fmt) {
    switch (fmt) {
      case "wav": return "WAV";
      case "mp3_128": return "MP3 128k";
      case "mp3_320": return "MP3 320k";
      case "ogg": return "OGG";
      default: return fmt;
    }
  }

  function platformName(p) {
    switch (p) {
      case "youtube": return "YouTube";
      case "soundcloud": return "SoundCloud";
      case "bandcamp": return "Bandcamp";
      default: return "Unsupported";
    }
  }

  function platformIconId(p) {
    switch (p) {
      case "youtube": return "brand-youtube";
      case "soundcloud": return "brand-soundcloud";
      case "bandcamp": return "brand-bandcamp";
      default: return "ph-warning-circle";
    }
  }

  function formatBytes(b) {
    if (!b || b <= 0) return "";
    if (b < 1024) return `${b} B`;
    if (b < 1024 * 1024) return `${(b / 1024).toFixed(0)} KB`;
    return `${(b / (1024 * 1024)).toFixed(1)} MB`;
  }

  function formatSpeed(bps) {
    if (!bps || bps <= 0) return "";
    if (bps < 1024 * 1024) return `${(bps / 1024).toFixed(0)} KB/s`;
    return `${(bps / (1024 * 1024)).toFixed(1)} MB/s`;
  }

  function formatTime(secs) {
    if (!Number.isFinite(secs) || secs < 0) return "0:00";
    const s = Math.floor(secs);
    const m = Math.floor(s / 60);
    const r = s % 60;
    return `${m}:${r.toString().padStart(2, "0")}`;
  }

  function toBase64UrlUtf8(str) {
    const bytes = new TextEncoder().encode(str);
    let bin = "";
    for (let i = 0; i < bytes.length; i++) bin += String.fromCharCode(bytes[i]);
    return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
  }

  function audioPreviewUrl(filePath) {
    const encoded = toBase64UrlUtf8(filePath);
    if (IS_MAC) return `bad-audio://localhost/${encoded}`;
    const proto = window.location.protocol === "https:" ? "https:" : "http:";
    return `${proto}//bad-audio.localhost/${encoded}`;
  }

  function exportJobToAndroidDownloads(job) {
    if (!IS_ANDROID || !window.BaDAndroid || !job) return;
    const plat = job.platform && job.platform !== "unknown" ? job.platform : "other";
    try {
      if (job.status === "done") {
        if (Array.isArray(job.tracks) && job.tracks.length > 0) {
          const folderName = (job.output_path || "").split(/[\\/]+/).filter(Boolean).pop() || "";
          const sub = folderName ? `downloaded/${plat}/${folderName}` : `downloaded/${plat}`;
          for (const tr of job.tracks) {
            if (tr.output_path && !exportedAndroidPaths.has(tr.output_path)) {
              exportedAndroidPaths.add(tr.output_path);
              window.BaDAndroid.exportToDownloads(tr.output_path, sub);
            }
          }
        } else if (job.output_path && !exportedAndroidPaths.has(job.output_path)) {
          exportedAndroidPaths.add(job.output_path);
          window.BaDAndroid.exportToDownloads(job.output_path, `downloaded/${plat}`);
        }
      } else if (job.status === "failed" && job.error_log_path && !exportedAndroidPaths.has(job.error_log_path)) {
        exportedAndroidPaths.add(job.error_log_path);
        window.BaDAndroid.exportToDownloads(job.error_log_path, `not_downloaded/${plat}`);
      }
    } catch {}
  }

  function escapeHtml(str) {
    return String(str)
      .replace(/&/g, "&amp;")
      .replace(/</g, "&lt;")
      .replace(/>/g, "&gt;")
      .replace(/"/g, "&quot;");
  }

  function isJobActive(job) {
    return ["queued", "detecting", "downloading", "converting"].includes(job.status);
  }

  function playablePathFor(job) {
    if (job.status !== "done") return null;
    if (job.preview_path && /\.(wav|mp3|ogg)$/i.test(job.preview_path)) return job.preview_path;
    if (job.output_path && /\.(wav|mp3|ogg)$/i.test(job.output_path)) return job.output_path;
    return null;
  }

  function isPlayableAudio(job) {
    return playablePathFor(job) !== null;
  }

  // Settings Sync
  function setFormat(fmt, persist = true) {
    state.selectedFormat = fmt;
    segButtons.forEach((btn) => btn.classList.toggle("active", btn.dataset.format === fmt));
    syncIndicators();
    if (persist && state.settings.output_dir) {
      state.settings.default_format = fmt;
      saveSettings();
    }
  }

  function syncSettingsUI() {
    outputDirLabel.textContent = shortenPath(state.settings.output_dir);
    btnChooseDir.title = state.settings.output_dir;

    const markSeg = (selector, val) => {
      document.querySelectorAll(`${selector} .mini-seg-btn`).forEach((b) => {
        b.classList.toggle("active", String(b.dataset.val) === String(val));
      });
    };

    markSeg("#seg-glass", state.settings.glass_mode || "clear");
    markSeg("#seg-theme", state.settings.theme_mode || "auto");
    markSeg("#seg-concurrency", state.settings.concurrency || 2);
    markSeg("#seg-samplerate", state.settings.sample_rate || "original");
    markSeg("#seg-naming", state.settings.filename_template || "artist_title");
    markSeg("#seg-duplicate", state.settings.duplicate_mode || "rename");

    optNormalize.checked = !!state.settings.normalize_volume;
    optTrimSilence.checked = !!state.settings.trim_silence;
    optPreferOpus.checked = !!state.settings.prefer_opus;
    optClipboard.checked = !!state.settings.clipboard_watch;
    optTray.checked = !!state.settings.minimize_to_tray;
  }

  async function saveSettings() {
    try {
      state.settings = await invoke("update_settings", { settings: state.settings });
      syncSettingsUI();
    } catch (err) {
      showToast(`Settings error: ${err}`);
    }
  }

  // Link Detection + Fast oEmbed Preview + Duplicate Guard
  let detectSeq = 0;
  let previewTimer = null;

  function isSecretKeyword(raw) {
    return raw.trim().toLowerCase() === "sora";
  }

  function openSecretModal() {
    secretModal.classList.remove("hidden");
  }

  function closeSecretModal() {
    secretModal.classList.add("hidden");
  }

  async function analyzeInput() {
    const raw = urlInput.value;
    btnClearInput.classList.toggle("hidden", raw.trim().length === 0);

    const seq = ++detectSeq;
    if (!raw.trim()) {
      state.detectedLinks = [];
      renderDetected();
      renderLinkPreviews([]);
      return;
    }

    if (isSecretKeyword(raw)) {
      state.detectedLinks = [];
      detectedStrip.classList.add("hidden");
      detectedStrip.innerHTML = "";
      renderLinkPreviews([]);
      btnDownload.disabled = false;
      btnDownloadLabel.textContent = "Download";
      return;
    }

    try {
      const links = await invoke("detect_links", { input: raw });
      if (seq !== detectSeq) return;
      state.detectedLinks = links;
      renderDetected();

      clearTimeout(previewTimer);
      const previewTargets = links.filter((l) => l.supported).slice(0, 3);
      if (!previewTargets.length) {
        renderLinkPreviews([]);
        return;
      }
      previewTimer = setTimeout(() => fetchPreviewsFor(previewTargets, seq), 220);
    } catch {
      state.detectedLinks = [];
      renderDetected();
      renderLinkPreviews([]);
    }
  }

  async function fetchPreviewsFor(targets, seq) {
    const results = [];
    for (const item of targets) {
      if (state.previewCache.has(item.url)) {
        const cached = state.previewCache.get(item.url);
        if (cached) results.push(cached);
        continue;
      }
      try {
        const p = await invoke("preview_link", { url: item.url });
        state.previewCache.set(item.url, p);
        results.push(p);
      } catch {
        state.previewCache.set(item.url, null);
      }
      if (seq !== detectSeq) return;
    }
    if (seq === detectSeq) {
      renderLinkPreviews(results);
    }
  }

  function renderLinkPreviews(previews) {
    if (!previews.length) {
      linkPreviewStrip.classList.add("hidden");
      linkPreviewStrip.innerHTML = "";
      return;
    }
    linkPreviewStrip.innerHTML = previews
      .map(
        (p) => `
      <div class="preview-pill" title="${escapeHtml(p.title)}">
        ${p.thumbnail ? `<img class="preview-thumb" src="${escapeHtml(p.thumbnail)}" alt="" loading="lazy" />` : `<div class="preview-thumb"></div>`}
        <div class="preview-meta">
          <span class="preview-title">${escapeHtml(p.title)}</span>
          ${p.author ? `<span class="preview-author">${escapeHtml(p.author)}</span>` : ""}
        </div>
      </div>`
      )
      .join("");
    linkPreviewStrip.classList.remove("hidden");
  }

  function renderDetected() {
    const links = state.detectedLinks;
    if (!links.length) {
      detectedStrip.classList.add("hidden");
      detectedStrip.innerHTML = "";
      btnDownload.disabled = true;
      btnDownloadLabel.textContent = "Download";
      return;
    }

    const counts = { youtube: 0, soundcloud: 0, bandcamp: 0, unknown: 0 };
    let dupCount = 0;
    for (const item of links) {
      counts[item.platform] = (counts[item.platform] || 0) + 1;
      if (item.already_downloaded_path) dupCount++;
    }

    const clsMap = { youtube: "ico-yt", soundcloud: "ico-sc", bandcamp: "ico-bc", unknown: "ico-unk" };
    const chips = [];
    for (const key of ["youtube", "soundcloud", "bandcamp", "unknown"]) {
      if (counts[key] > 0) {
        chips.push(
          `<span class="chip"><svg class="ico ico-xs ${clsMap[key]}"><use href="#${platformIconId(key)}"/></svg>${platformName(key)} ${counts[key]}</span>`
        );
      }
    }
    if (dupCount > 0) {
      chips.push(
        `<span class="chip dup" title="Already downloaded previously"><svg class="ico ico-xs"><use href="#ph-check-circle"/></svg>${dupCount === 1 ? "Already in library" : `${dupCount} already in library`}</span>`
      );
    }

    detectedStrip.innerHTML = chips.join("");
    detectedStrip.classList.remove("hidden");
    btnDownload.disabled = false;
    btnDownloadLabel.textContent = links.length === 1 ? "Download" : `Download (${links.length})`;
  }

  // Live Batch Summary Bar
  function updateBatchSummary() {
    const active = state.jobs.filter(isJobActive);
    if (!active.length) {
      batchSummary.classList.add("hidden");
      return;
    }
    batchSummary.classList.remove("hidden");

    const sumPct = active.reduce((acc, j) => acc + Math.max(0, Math.min(100, j.progress || 0)), 0);
    const avgPct = Math.round(sumPct / active.length);
    const totalSpeed = active.reduce((acc, j) => acc + (j.speed_bps || 0), 0);
    const remainingBytes = active.reduce((acc, j) => {
      if (j.total_bytes && j.downloaded_bytes && j.total_bytes > j.downloaded_bytes) {
        return acc + (j.total_bytes - j.downloaded_bytes);
      }
      return acc;
    }, 0);

    batchSummaryLabel.textContent =
      active.length === 1
        ? `Processing 1 item`
        : `Processing ${active.length} items`;
    batchSummarySpeed.textContent = totalSpeed > 0 ? formatSpeed(totalSpeed) : "";
    if (totalSpeed > 0 && remainingBytes > 0) {
      const etaSecs = Math.ceil(remainingBytes / totalSpeed);
      batchSummaryEta.textContent = etaSecs < 60 ? `~${etaSecs}s left` : `~${formatTime(etaSecs)} left`;
    } else {
      batchSummaryEta.textContent = "";
    }
    batchSummaryPct.textContent = `${avgPct}%`;
    batchFill.style.width = `${Math.max(4, avgPct)}%`;
  }

  // Queue Card Rendering
  function buildMetaStatsHtml(job) {
    if (isJobActive(job)) {
      const parts = [job.detail || "Working"];
      if (job.downloaded_bytes) {
        const sizeStr = job.total_bytes
          ? `${formatBytes(job.downloaded_bytes)} / ${formatBytes(job.total_bytes)}`
          : formatBytes(job.downloaded_bytes);
        parts.push(sizeStr);
      }
      if (job.speed_bps) parts.push(formatSpeed(job.speed_bps));
      return `<span class="job-detail js-detail">${escapeHtml(parts.join(" · "))}</span>`;
    }

    if (job.status === "done") {
      const items = [];
      if (job.source_info) items.push(job.source_info);
      if (job.file_size_bytes) items.push(formatBytes(job.file_size_bytes));
      if (job.duration_secs) items.push(formatTime(job.duration_secs));
      if (typeof job.lufs === "number" && Number.isFinite(job.lufs)) {
        items.push(`${job.lufs.toFixed(1)} LUFS`);
      }
      if (!items.length && job.detail) items.push(job.detail);
      return items
        .map(
          (txt, idx) =>
            (idx > 0 ? `<span class="meta-sep" aria-hidden="true"></span>` : "") +
            `<span class="meta-stat">${escapeHtml(txt)}</span>`
        )
        .join("");
    }

    return `<span class="job-detail js-detail" title="${escapeHtml(job.error_summary || job.detail || "")}">${escapeHtml(job.detail || "")}</span>`;
  }

  function statusBadge(job) {
    if (job.status === "done") return `<span class="status-pill done">Done</span>`;
    if (job.status === "failed") return `<span class="status-pill failed">Failed</span>`;
    if (job.status === "cancelled") return `<span class="status-pill cancelled">Cancelled</span>`;
    const map = {
      queued: "Queued",
      detecting: "Inspecting",
      downloading: "Downloading",
      converting: "Encoding",
    };
    return `<span class="status-pill active js-status">${map[job.status] || job.status}</span>`;
  }

  function buildCardSignature(job) {
    const expanded = state.expandedJobs.has(job.id) ? "1" : "0";
    const trackCount = Array.isArray(job.tracks) ? job.tracks.length : 0;
    return [
      job.status,
      job.artwork_url || "",
      job.output_path || "",
      job.preview_path || "",
      job.error_log_path || "",
      job.title || "",
      job.source_info || "",
      job.file_size_bytes || 0,
      job.lufs || "",
      trackCount,
      expanded,
    ].join("|");
  }

  function buildCardInnerHTML(job) {
    const active = isJobActive(job);
    const playable = isPlayableAudio(job);
    const isThisPlaying = state.nowPlaying && state.nowPlaying.jobId === job.id && state.isPlaying;
    const title = job.title || job.url;
    const hasTracks = Array.isArray(job.tracks) && job.tracks.length > 1;
    const isExpanded = state.expandedJobs.has(job.id);
    const clsMap = { youtube: "ico-yt", soundcloud: "ico-sc", bandcamp: "ico-bc", unknown: "ico-unk" };

    const artInner = job.artwork_url
      ? `<img src="${escapeHtml(job.artwork_url)}" alt="" loading="lazy" />`
      : `<svg class="ico ico-md"><use href="#${platformIconId(job.platform)}"/></svg>`;

    const artPlayBtn = playable
      ? `<button type="button" class="art-play-overlay js-card-play" data-action="toggle-play" data-id="${job.id}" title="Play / Pause">
           <svg class="ico ico-sm"><use href="#${isThisPlaying ? "ph-pause-fill" : "ph-play-fill"}"/></svg>
         </button>`
      : "";

    const doneBadge =
      job.status === "done"
        ? `<span class="art-done-badge" title="Completed"><svg class="ico" style="width:10px;height:10px"><use href="#ph-check"/></svg></span>`
        : "";

    const dragHandle =
      job.status === "queued"
        ? `<div class="drag-handle" title="Drag to reorder"><svg class="ico ico-sm"><use href="#ph-dots-six-vertical"/></svg></div>`
        : "";

    let actionsHtml = "";
    if (active) {
      actionsHtml = `<button type="button" class="mini-btn danger" data-action="cancel" data-id="${job.id}">Cancel</button>`;
    } else if (job.status === "done") {
      if (hasTracks) {
        actionsHtml += `<button type="button" class="mini-btn expand-btn ${isExpanded ? "open" : ""}" data-action="toggle-tracks" data-id="${job.id}" title="Show ${job.tracks.length} tracks">
          <span>${job.tracks.length}</span>
          <svg class="ico ico-xs"><use href="#ph-caret-down"/></svg>
        </button>`;
      }
      if (job.output_path) {
        if (IS_ANDROID) {
          actionsHtml += `<button type="button" class="mini-btn icon-only" data-action="card-menu" data-id="${job.id}" title="Options" aria-label="Options">
            <svg class="ico ico-xs"><use href="#ph-dots-six-vertical"/></svg>
          </button>`;
        } else {
          actionsHtml += `<button type="button" class="mini-btn" data-action="open" data-path="${escapeHtml(job.output_path)}" title="Reveal in ${FILE_MANAGER}">
            <svg class="ico ico-xs"><use href="#ph-folder-open"/></svg><span>Show</span>
          </button>`;
        }
      }
      actionsHtml += `<button type="button" class="mini-btn icon-only" data-action="remove" data-id="${job.id}" title="Remove from list" aria-label="Remove">
        <svg class="ico ico-xs"><use href="#ph-x"/></svg>
      </button>`;
    } else if (job.status === "failed" || job.status === "cancelled") {
      if (job.error_log_path) {
        actionsHtml += `<button type="button" class="mini-btn" data-action="open" data-path="${escapeHtml(job.error_log_path)}" title="Open error log">
          <svg class="ico ico-xs"><use href="#ph-file-text"/></svg><span>Log</span>
        </button>`;
        actionsHtml += `<button type="button" class="mini-btn icon-only" data-action="bug" data-id="${job.id}" title="Copy bug report for Discord ${DISCORD_HANDLE}">
          <svg class="ico ico-xs"><use href="#ph-bug"/></svg>
        </button>`;
      }
      actionsHtml += `<button type="button" class="mini-btn" data-action="retry" data-id="${job.id}">
        <svg class="ico ico-xs"><use href="#ph-arrows-clockwise"/></svg><span>Retry</span>
      </button>`;
      actionsHtml += `<button type="button" class="mini-btn icon-only" data-action="remove" data-id="${job.id}" title="Remove from list" aria-label="Remove">
        <svg class="ico ico-xs"><use href="#ph-x"/></svg>
      </button>`;
    }

    const progressHtml = active
      ? `<div class="progress-row">
           <div class="progress-track">
             <div class="progress-fill js-fill ${job.status === "converting" ? "converting" : ""}" style="width:${Math.max(2, Math.min(100, job.progress || 0))}%"></div>
           </div>
           <span class="progress-pct js-pct">${Math.round(job.progress || 0)}%</span>
         </div>`
      : "";

    let drawerHtml = "";
    if (hasTracks && isExpanded) {
      const rows = job.tracks
        .map((tr, i) => {
          const playingThis = state.nowPlaying && state.nowPlaying.path === tr.output_path && state.isPlaying;
          return `<div class="track-row ${playingThis ? "playing" : ""}" data-track-path="${escapeHtml(tr.output_path)}">
            <span class="track-idx">${i + 1}</span>
            <button type="button" class="mini-btn icon-only" data-action="play-track" data-id="${job.id}" data-track-idx="${i}" title="Play track">
              <svg class="ico ico-xs"><use href="#${playingThis ? "ph-pause-fill" : "ph-play-fill"}"/></svg>
            </button>
            <span class="track-name" title="${escapeHtml(tr.title)}">${escapeHtml(tr.title)}</span>
            <span class="track-meta">${tr.duration_secs ? formatTime(tr.duration_secs) : ""}${tr.file_size_bytes ? ` · ${formatBytes(tr.file_size_bytes)}` : ""}</span>
            <button type="button" class="mini-btn icon-only" data-action="open" data-path="${escapeHtml(tr.output_path)}" title="Reveal in Explorer">
              <svg class="ico ico-xs"><use href="#ph-folder-open"/></svg>
            </button>
          </div>`;
        })
        .join("");
      drawerHtml = `<div class="track-drawer">${rows}</div>`;
    }

    return `
      <div class="job-main">
        ${dragHandle}
        <div class="art-wrap">${artInner}${artPlayBtn}${doneBadge}</div>
        <div class="job-info">
          <div class="job-title js-title" title="${escapeHtml(title)}">${escapeHtml(title)}</div>
          <div class="job-meta">
            <span class="platform-pill">
              <svg class="ico ico-xs ${clsMap[job.platform] || "ico-unk"}"><use href="#${platformIconId(job.platform)}"/></svg>
              <span>${platformName(job.platform)}</span>
            </span>
            <span class="fmt-badge">${formatLabel(job.format)}</span>
            ${statusBadge(job)}
            ${buildMetaStatsHtml(job)}
          </div>
        </div>
        <div class="job-actions">${actionsHtml}</div>
      </div>
      ${progressHtml}
      ${drawerHtml}
    `;
  }

  function updateCardInPlace(card, job) {
    const titleEl = card.querySelector(".js-title");
    const newTitle = job.title || job.url;
    if (titleEl && titleEl.textContent !== newTitle) {
      titleEl.textContent = newTitle;
      titleEl.title = newTitle;
    }

    const detailEl = card.querySelector(".js-detail");
    if (detailEl && isJobActive(job)) {
      const parts = [job.detail || "Working"];
      if (job.downloaded_bytes) {
        const sizeStr = job.total_bytes
          ? `${formatBytes(job.downloaded_bytes)} / ${formatBytes(job.total_bytes)}`
          : formatBytes(job.downloaded_bytes);
        parts.push(sizeStr);
      }
      if (job.speed_bps) parts.push(formatSpeed(job.speed_bps));
      detailEl.textContent = parts.join(" · ");
    }

    const fillEl = card.querySelector(".js-fill");
    if (fillEl) {
      fillEl.style.width = `${Math.max(2, Math.min(100, job.progress || 0))}%`;
      fillEl.classList.toggle("converting", job.status === "converting");
    }

    const pctEl = card.querySelector(".js-pct");
    if (pctEl) pctEl.textContent = `${Math.round(job.progress || 0)}%`;

    if (job.ambient_rgb) {
      const [r, g, b] = job.ambient_rgb;
      card.style.setProperty("--ambient", `rgba(${r}, ${g}, ${b}, 0.24)`);
    }
  }

  function updatePlayingCardStates() {
    queueList.querySelectorAll(".job-card").forEach((card) => {
      const isPlayingCard = state.nowPlaying && state.nowPlaying.jobId === card.dataset.id && state.isPlaying;
      card.classList.toggle("playing", !!isPlayingCard);
      const useEl = card.querySelector(".js-card-play use");
      if (useEl) useEl.setAttribute("href", isPlayingCard ? "#ph-pause-fill" : "#ph-play-fill");
    });
    queueList.querySelectorAll(".track-row").forEach((row) => {
      const isPlayingRow = state.nowPlaying && state.nowPlaying.path === row.dataset.trackPath && state.isPlaying;
      row.classList.toggle("playing", !!isPlayingRow);
      const useEl = row.querySelector("button[data-action='play-track'] use");
      if (useEl) useEl.setAttribute("href", isPlayingRow ? "#ph-pause-fill" : "#ph-play-fill");
    });
  }

  function getFilteredJobs() {
    const q = state.search.trim().toLowerCase();
    return state.jobs.filter((job) => {
      if (state.filter === "active" && !isJobActive(job)) return false;
      if (state.filter === "done" && job.status !== "done") return false;
      if (state.filter === "failed" && job.status !== "failed" && job.status !== "cancelled") return false;
      if (q) {
        const hay = `${job.title || ""} ${job.url || ""} ${job.platform || ""} ${job.format || ""}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }

  function updateToolbarCounters() {
    const all = state.jobs.length;
    const active = state.jobs.filter(isJobActive).length;
    const done = state.jobs.filter((j) => j.status === "done").length;
    const failed = state.jobs.filter((j) => j.status === "failed" || j.status === "cancelled").length;
    const hasFinished = done + failed > 0;
    const hasFailedLogs = state.jobs.some((j) => j.error_log_path);

    document.getElementById("count-all").textContent = all;
    document.getElementById("count-active").textContent = active;
    document.getElementById("count-done").textContent = done;
    document.getElementById("count-failed").textContent = failed;

    btnCancelAll.classList.toggle("hidden", active === 0);
    btnRetryFailed.classList.toggle("hidden", failed === 0);
    btnCopyFailed.classList.toggle("hidden", state.jobs.filter((j) => j.status === "failed").length === 0);
    btnOpenFailed.classList.toggle("hidden", !hasFailedLogs);
    btnClearFinished.classList.toggle("hidden", !hasFinished);

    updateBatchSummary();
  }

  function renderJobs(newIds = null) {
    updateToolbarCounters();
    const visible = getFilteredJobs();

    if (!visible.length) {
      queueList.querySelectorAll(".job-card").forEach((n) => n.remove());
      cardSignatures.clear();
      emptyState.classList.remove("hidden");
      return;
    }

    emptyState.classList.add("hidden");
    const visibleIds = new Set(visible.map((j) => j.id));

    queueList.querySelectorAll(".job-card").forEach((el) => {
      if (!visibleIds.has(el.dataset.id)) {
        el.remove();
        cardSignatures.delete(el.dataset.id);
      }
    });

    let anchor = null;
    for (const job of visible) {
      let card = queueList.querySelector(`.job-card[data-id="${CSS.escape(job.id)}"]`);
      const sig = buildCardSignature(job);

      if (!card) {
        card = document.createElement("article");
        card.className = "job-card";
        if (newIds && newIds.has(job.id)) card.classList.add("entering");
        card.dataset.id = job.id;
        card.draggable = job.status === "queued";
        if (job.ambient_rgb) {
          const [r, g, b] = job.ambient_rgb;
          card.style.setProperty("--ambient", `rgba(${r}, ${g}, ${b}, 0.24)`);
        }
        card.innerHTML = buildCardInnerHTML(job);
        cardSignatures.set(job.id, sig);
        if (!anchor) queueList.prepend(card);
        else anchor.after(card);
      } else {
        card.draggable = job.status === "queued";
        if (cardSignatures.get(job.id) !== sig) {
          card.innerHTML = buildCardInnerHTML(job);
          cardSignatures.set(job.id, sig);
        } else {
          updateCardInPlace(card, job);
        }
        const expectedPrev = anchor;
        if (expectedPrev && expectedPrev.nextElementSibling !== card) {
          expectedPrev.after(card);
        } else if (!expectedPrev && queueList.firstElementChild !== card) {
          queueList.prepend(card);
        }
      }
      anchor = card;
    }

    updatePlayingCardStates();
  }

  function upsertJob(job) {
    exportJobToAndroidDownloads(job);
    const idx = state.jobs.findIndex((j) => j.id === job.id);
    const isNew = idx < 0;
    if (isNew) state.jobs.unshift(job);
    else state.jobs[idx] = job;
    renderJobs(isNew ? new Set([job.id]) : null);
  }

  // ================================================================
  // Floating Now Playing Dock, HiDPI Canvas Waveform & Clip Studio
  // ================================================================
  function collectPlayableList() {
    const items = [];
    for (const job of state.jobs) {
      if (job.status !== "done") continue;
      if (Array.isArray(job.tracks) && job.tracks.length > 1) {
        job.tracks.forEach((tr) => {
          items.push({
            jobId: job.id,
            path: tr.output_path,
            title: tr.title,
            subtitle: `${formatLabel(job.format)}${typeof tr.lufs === "number" ? ` · ${tr.lufs.toFixed(1)} LUFS` : ""}`,
            artworkUrl: job.artwork_url || null,
            ambientRgb: job.ambient_rgb || null,
            waveform: tr.waveform || job.waveform || null,
            duration: tr.duration_secs || 0,
            format: job.format,
            lufs: tr.lufs,
            truePeakDb: tr.true_peak_db,
          });
        });
      } else {
        const p = playablePathFor(job);
        if (p) {
          const subs = [formatLabel(job.format)];
          if (typeof job.lufs === "number") subs.push(`${job.lufs.toFixed(1)} LUFS`);
          if (typeof job.true_peak_db === "number") subs.push(`${job.true_peak_db.toFixed(1)} dBTP`);
          items.push({
            jobId: job.id,
            path: p,
            title: job.title || "Audio Track",
            subtitle: subs.join(" · "),
            artworkUrl: job.artwork_url || null,
            ambientRgb: job.ambient_rgb || null,
            waveform: job.waveform || null,
            duration: job.duration_secs || 0,
            format: job.format,
            lufs: job.lufs,
            truePeakDb: job.true_peak_db,
          });
        }
      }
    }
    return items;
  }

  function updateMediaSession(item) {
    if (!("mediaSession" in navigator) || !item) return;
    try {
      navigator.mediaSession.metadata = new MediaMetadata({
        title: item.title || "BaD Audio",
        artist: item.subtitle || "BaD — Batch Audio Downloader",
        artwork: item.artworkUrl ? [{ src: item.artworkUrl, sizes: "512x512", type: "image/jpeg" }] : [],
      });
      navigator.mediaSession.setActionHandler("play", () => toggleDockPlay());
      navigator.mediaSession.setActionHandler("pause", () => toggleDockPlay());
      navigator.mediaSession.setActionHandler("previoustrack", () => playAdjacentTrack(-1));
      navigator.mediaSession.setActionHandler("nexttrack", () => playAdjacentTrack(1));
      navigator.mediaSession.setActionHandler("seekbackward", () => seekRelative(-5));
      navigator.mediaSession.setActionHandler("seekforward", () => seekRelative(5));
    } catch {}
  }

  function syncDockUI() {
    const item = state.nowPlaying;
    if (!item) {
      playerDock.classList.add("hidden");
      return;
    }
    playerDock.classList.remove("hidden");
    dockTitle.textContent = item.title;
    dockTitle.title = item.title;
    dockSub.textContent = item.subtitle;

    if (item.artworkUrl) {
      dockArt.innerHTML = `<img src="${escapeHtml(item.artworkUrl)}" alt="" />`;
    } else {
      dockArt.innerHTML = `<svg class="ico ico-md"><use href="#ph-music-notes"/></svg>`;
    }

    if (item.ambientRgb) {
      const [r, g, b] = item.ambientRgb;
      playerDock.style.setProperty("--dock-rgb", `rgba(${r}, ${g}, ${b}, 0.55)`);
    } else {
      playerDock.style.removeProperty("--dock-rgb");
    }

    dockIcoPlay.classList.toggle("hidden", state.isPlaying);
    dockIcoPause.classList.toggle("hidden", !state.isPlaying);
    dockClipToggle.classList.toggle("active", state.clipMode);
    dockClipBar.classList.toggle("hidden", !state.clipMode);
    dockDur.textContent = formatTime(previewAudio.duration || item.duration || 0);
    updateClipReadout();
    drawDockWaveform();
  }

  function startTrackItem(item) {
    if (!item || !item.path) return;

    // Toggle if same track already loaded
    if (state.nowPlaying && state.nowPlaying.path === item.path) {
      toggleDockPlay();
      return;
    }

    state.nowPlaying = item;
    state.clipPreviewEnd = null;
    const dur = item.duration || 30;
    state.clipStart = Math.max(0, Math.min(dur * 0.15, dur - 2));
    state.clipEnd = Math.min(dur, state.clipStart + Math.min(15, dur * 0.45));
    if (state.clipEnd <= state.clipStart + 0.5) {
      state.clipStart = 0;
      state.clipEnd = dur;
    }

    ensureAudioAnalyser();
    if (audioCtx && audioCtx.state === "suspended") {
      audioCtx.resume().catch(() => {});
    }

    previewAudio.pause();
    previewAudio.removeAttribute("src");
    previewAudio.load();
    previewAudio.volume = state.muted ? 0 : state.volume;
    previewAudio.src = `${audioPreviewUrl(item.path)}?v=${Date.now()}`;
    previewAudio.load();

    state.isPlaying = true;
    syncDockUI();
    updatePlayingCardStates();
    updateMediaSession(item);
    startWaveLoop();

    previewAudio.play().catch((err) => {
      state.isPlaying = false;
      syncDockUI();
      updatePlayingCardStates();
      showToast(`Audio playback error: ${err?.message || err}`);
    });
  }

  function togglePlayJob(jobId) {
    const job = state.jobs.find((j) => j.id === jobId);
    if (!job) return;
    const p = playablePathFor(job);
    if (!p) {
      showToast("Audio file is not playable");
      return;
    }
    const subs = [formatLabel(job.format)];
    if (typeof job.lufs === "number") subs.push(`${job.lufs.toFixed(1)} LUFS`);
    if (typeof job.true_peak_db === "number") subs.push(`${job.true_peak_db.toFixed(1)} dBTP`);

    startTrackItem({
      jobId: job.id,
      path: p,
      title: job.title || "Audio Track",
      subtitle: subs.join(" · "),
      artworkUrl: job.artwork_url || null,
      ambientRgb: job.ambient_rgb || null,
      waveform: job.waveform || null,
      duration: job.duration_secs || 0,
      format: job.format,
      lufs: job.lufs,
      truePeakDb: job.true_peak_db,
    });
  }

  function togglePlayTrackFromJob(jobId, trackIdx) {
    const job = state.jobs.find((j) => j.id === jobId);
    if (!job || !Array.isArray(job.tracks) || !job.tracks[trackIdx]) return;
    const tr = job.tracks[trackIdx];
    const subs = [formatLabel(job.format)];
    if (typeof tr.lufs === "number") subs.push(`${tr.lufs.toFixed(1)} LUFS`);
    if (typeof tr.true_peak_db === "number") subs.push(`${tr.true_peak_db.toFixed(1)} dBTP`);
    startTrackItem({
      jobId: job.id,
      path: tr.output_path,
      title: tr.title,
      subtitle: subs.join(" · "),
      artworkUrl: job.artwork_url || null,
      ambientRgb: job.ambient_rgb || null,
      waveform: tr.waveform || job.waveform || null,
      duration: tr.duration_secs || 0,
      format: job.format,
      lufs: tr.lufs,
      truePeakDb: tr.true_peak_db,
    });
  }

  function toggleDockPlay() {
    if (!state.nowPlaying) return;
    if (previewAudio.paused) {
      if (audioCtx && audioCtx.state === "suspended") audioCtx.resume().catch(() => {});
      previewAudio.play().then(() => {
        state.isPlaying = true;
        syncDockUI();
        updatePlayingCardStates();
        startWaveLoop();
      }).catch(() => {});
    } else {
      previewAudio.pause();
      state.isPlaying = false;
      state.clipPreviewEnd = null;
      if (audioCtx && audioCtx.state === "running") audioCtx.suspend().catch(() => {});
      syncDockUI();
      updatePlayingCardStates();
    }
  }

  function playAdjacentTrack(delta) {
    const list = collectPlayableList();
    if (!list.length) return;
    const curIdx = state.nowPlaying ? list.findIndex((x) => x.path === state.nowPlaying.path) : -1;
    const nextIdx = curIdx < 0 ? 0 : (curIdx + delta + list.length) % list.length;
    startTrackItem(list[nextIdx]);
  }

  function seekRelative(secs) {
    if (!state.nowPlaying || !Number.isFinite(previewAudio.duration)) return;
    previewAudio.currentTime = Math.max(0, Math.min(previewAudio.duration, previewAudio.currentTime + secs));
    drawDockWaveform();
  }

  // HiDPI Retina Canvas 96-Bar Waveform + Clip Handles
  let hoverRatio = null;
  let draggingClipHandle = null; // "start" | "end" | "scrub" | null

  function effectiveDuration() {
    if (Number.isFinite(previewAudio.duration) && previewAudio.duration > 0) return previewAudio.duration;
    return state.nowPlaying?.duration || 1;
  }

  function updateClipReadout() {
    const s = Math.max(0, state.clipStart);
    const e = Math.max(s + 0.1, state.clipEnd);
    clipRangeText.textContent = `${formatTime(s)} — ${formatTime(e)}`;
    clipLenText.textContent = `(${(e - s).toFixed(1)}s)`;
  }

  function drawDockWaveform() {
    const item = state.nowPlaying;
    if (!item || !dockWaveCanvas) return;
    const rect = dockWaveWrap.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;

    const dpr = window.devicePixelRatio || 1;
    const w = Math.round(rect.width * dpr);
    const h = Math.round(rect.height * dpr);
    if (dockWaveCanvas.width !== w || dockWaveCanvas.height !== h) {
      dockWaveCanvas.width = w;
      dockWaveCanvas.height = h;
    }

    const ctx = dockWaveCanvas.getContext("2d");
    ctx.clearRect(0, 0, w, h);

    const bars = Array.isArray(item.waveform) && item.waveform.length >= 16
      ? item.waveform
      : Array.from({ length: 96 }, (_, i) => 22 + Math.round(Math.abs(Math.sin(i * 0.28)) * 58));

    const dur = effectiveDuration();
    const cur = Number.isFinite(previewAudio.currentTime) ? previewAudio.currentTime : 0;
    const playRatio = Math.max(0, Math.min(1, cur / dur));

    const styles = getComputedStyle(document.documentElement);
    const accent = styles.getPropertyValue("--accent").trim() || "#0071e3";
    const isDark = document.documentElement.getAttribute("data-theme") === "dark";
    const unplayedColor = isDark ? "rgba(255,255,255,0.22)" : "rgba(20,20,28,0.18)";
    const hoverColor = isDark ? "rgba(255,255,255,0.42)" : "rgba(20,20,28,0.34)";

    // Clip selection background band
    let clipS = 0;
    let clipE = 1;
    if (state.clipMode) {
      clipS = Math.max(0, Math.min(1, state.clipStart / dur));
      clipE = Math.max(clipS, Math.min(1, state.clipEnd / dur));
      ctx.fillStyle = isDark ? "rgba(10, 132, 255, 0.20)" : "rgba(0, 113, 227, 0.14)";
      ctx.fillRect(clipS * w, 0, (clipE - clipS) * w, h);
    }

    const count = bars.length;
    const slot = w / count;
    const barW = Math.max(1.5 * dpr, slot * 0.56);
    const radius = barW / 2;
    const midY = h / 2;

    for (let i = 0; i < count; i++) {
      const r = (i + 0.5) / count;
      const amp = Math.max(0.12, Math.min(1, (bars[i] || 15) / 100));
      const barH = Math.max(3 * dpr, amp * (h - 6 * dpr));
      const x = i * slot + (slot - barW) / 2;
      const y = midY - barH / 2;

      if (r <= playRatio) {
        ctx.fillStyle = accent;
      } else if (hoverRatio !== null && r <= hoverRatio) {
        ctx.fillStyle = hoverColor;
      } else {
        ctx.fillStyle = unplayedColor;
      }

      if (state.clipMode && (r < clipS || r > clipE)) {
        ctx.globalAlpha = 0.35;
      } else {
        ctx.globalAlpha = 1;
      }

      ctx.beginPath();
      ctx.roundRect(x, y, barW, barH, radius);
      ctx.fill();
    }
    ctx.globalAlpha = 1;

    // Hover cursor line
    if (hoverRatio !== null) {
      ctx.fillStyle = isDark ? "rgba(255,255,255,0.55)" : "rgba(0,0,0,0.35)";
      ctx.fillRect(hoverRatio * w, 2 * dpr, 1 * dpr, h - 4 * dpr);
    }

    // Clip handles
    if (state.clipMode) {
      const drawHandle = (ratio) => {
        const hx = Math.max(2 * dpr, Math.min(w - 2 * dpr, ratio * w));
        ctx.fillStyle = accent;
        ctx.fillRect(hx - 1.2 * dpr, 0, 2.4 * dpr, h);
        ctx.beginPath();
        ctx.roundRect(hx - 4.5 * dpr, 2 * dpr, 9 * dpr, 10 * dpr, 3 * dpr);
        ctx.fill();
      };
      drawHandle(clipS);
      drawHandle(clipE);
    }
  }

  function startWaveLoop() {
    if (waveRafId) cancelAnimationFrame(waveRafId);
    const tick = () => {
      if (!state.nowPlaying || !state.isPlaying) {
        waveRafId = null;
        dockGlow.style.opacity = "0.18";
        return;
      }
      const cur = previewAudio.currentTime || 0;
      const dur = effectiveDuration();
      dockCur.textContent = formatTime(cur);
      dockDur.textContent = formatTime(dur);

      if (state.clipPreviewEnd !== null && cur >= state.clipPreviewEnd) {
        previewAudio.pause();
        state.isPlaying = false;
        state.clipPreviewEnd = null;
        syncDockUI();
        updatePlayingCardStates();
        return;
      }

      // Subtle bass-reactive dock ambient glow
      if (analyser && analyserData) {
        analyser.getByteFrequencyData(analyserData);
        const bass = (analyserData[0] + analyserData[1] + analyserData[2] + analyserData[3]) / (4 * 255);
        dockGlow.style.opacity = (0.16 + bass * 0.34).toFixed(3);
      }

      drawDockWaveform();
      waveRafId = requestAnimationFrame(tick);
    };
    waveRafId = requestAnimationFrame(tick);
  }

  // Waveform Pointer Scrubbing & Clip Handle Dragging
  function ratioFromPointer(e) {
    const rect = dockWaveWrap.getBoundingClientRect();
    return Math.max(0, Math.min(1, (e.clientX - rect.left) / Math.max(1, rect.width)));
  }

  dockWaveWrap.addEventListener("pointerdown", (e) => {
    if (!state.nowPlaying) return;
    dockWaveWrap.setPointerCapture(e.pointerId);
    const r = ratioFromPointer(e);
    const dur = effectiveDuration();

    if (state.clipMode) {
      const sR = state.clipStart / dur;
      const eR = state.clipEnd / dur;
      if (Math.abs(r - sR) < 0.035) {
        draggingClipHandle = "start";
        return;
      }
      if (Math.abs(r - eR) < 0.035) {
        draggingClipHandle = "end";
        return;
      }
    }

    draggingClipHandle = "scrub";
    previewAudio.currentTime = r * dur;
    dockCur.textContent = formatTime(previewAudio.currentTime);
    drawDockWaveform();
  });

  dockWaveWrap.addEventListener("pointermove", (e) => {
    if (!state.nowPlaying) return;
    const r = ratioFromPointer(e);
    const dur = effectiveDuration();
    hoverRatio = r;

    // Floating hover time tooltip
    dockWaveTip.textContent = formatTime(r * dur);
    dockWaveTip.style.left = `${(r * 100).toFixed(2)}%`;
    dockWaveTip.classList.remove("hidden");

    if (draggingClipHandle === "start") {
      state.clipStart = Math.max(0, Math.min(state.clipEnd - 0.5, r * dur));
      updateClipReadout();
    } else if (draggingClipHandle === "end") {
      state.clipEnd = Math.min(dur, Math.max(state.clipStart + 0.5, r * dur));
      updateClipReadout();
    } else if (draggingClipHandle === "scrub") {
      previewAudio.currentTime = r * dur;
      dockCur.textContent = formatTime(previewAudio.currentTime);
    }
    drawDockWaveform();
  });

  dockWaveWrap.addEventListener("pointerup", () => {
    draggingClipHandle = null;
  });

  dockWaveWrap.addEventListener("pointerleave", () => {
    if (!draggingClipHandle) {
      hoverRatio = null;
      dockWaveTip.classList.add("hidden");
      drawDockWaveform();
    }
  });

  previewAudio.addEventListener("loadedmetadata", () => {
    if (state.nowPlaying && Number.isFinite(previewAudio.duration)) {
      state.nowPlaying.duration = previewAudio.duration;
      if (state.clipEnd > previewAudio.duration) {
        state.clipEnd = previewAudio.duration;
        state.clipStart = Math.min(state.clipStart, Math.max(0, state.clipEnd - 2));
        updateClipReadout();
      }
      dockDur.textContent = formatTime(previewAudio.duration);
      drawDockWaveform();
    }
  });

  previewAudio.addEventListener("ended", () => {
    state.isPlaying = false;
    state.clipPreviewEnd = null;
    if (audioCtx && audioCtx.state === "running") audioCtx.suspend().catch(() => {});
    syncDockUI();
    updatePlayingCardStates();
  });

  dockPlay.addEventListener("click", toggleDockPlay);
  dockPrev.addEventListener("click", () => playAdjacentTrack(-1));
  dockNext.addEventListener("click", () => playAdjacentTrack(1));

  dockClipToggle.addEventListener("click", () => {
    state.clipMode = !state.clipMode;
    if (state.clipMode && state.nowPlaying) {
      const dur = effectiveDuration();
      if (state.clipEnd <= state.clipStart + 0.4 || state.clipEnd > dur) {
        state.clipStart = Math.max(0, Math.min(dur * 0.15, dur - 2));
        state.clipEnd = Math.min(dur, state.clipStart + Math.min(15, dur * 0.5));
      }
    }
    syncDockUI();
  });

  dockMute.addEventListener("click", () => {
    state.muted = !state.muted;
    previewAudio.volume = state.muted ? 0 : state.volume;
    dockIcoVol.classList.toggle("hidden", state.muted);
    dockIcoMuted.classList.toggle("hidden", !state.muted);
  });

  dockVolume.addEventListener("input", () => {
    state.volume = Number(dockVolume.value);
    state.muted = state.volume === 0;
    previewAudio.volume = state.volume;
    dockIcoVol.classList.toggle("hidden", state.muted);
    dockIcoMuted.classList.toggle("hidden", !state.muted);
  });

  dockClose.addEventListener("click", () => {
    previewAudio.pause();
    state.isPlaying = false;
    state.nowPlaying = null;
    state.clipMode = false;
    if (audioCtx && audioCtx.state === "running") audioCtx.suspend().catch(() => {});
    playerDock.classList.add("hidden");
    updatePlayingCardStates();
  });

  document.getElementById("clip-format-seg").addEventListener("click", (e) => {
    const btn = e.target.closest(".mini-seg-btn");
    if (!btn) return;
    state.clipFormat = btn.dataset.val;
    document.querySelectorAll("#clip-format-seg .mini-seg-btn").forEach((b) => {
      b.classList.toggle("active", b === btn);
    });
  });

  btnPreviewClip.addEventListener("click", () => {
    if (!state.nowPlaying) return;
    previewAudio.currentTime = state.clipStart;
    state.clipPreviewEnd = state.clipEnd;
    if (audioCtx && audioCtx.state === "suspended") audioCtx.resume().catch(() => {});
    previewAudio.play().then(() => {
      state.isPlaying = true;
      syncDockUI();
      updatePlayingCardStates();
      startWaveLoop();
    }).catch(() => {});
  });

  btnExportClip.addEventListener("click", async () => {
    if (!state.nowPlaying) return;
    btnExportClip.disabled = true;
    btnExportClip.textContent = "Exporting...";
    try {
      const created = await invoke("export_audio_clip", {
        request: {
          source_path: state.nowPlaying.path,
          start_secs: state.clipStart,
          end_secs: state.clipEnd,
          format: state.clipFormat,
          title: state.nowPlaying.title,
        },
      });
      upsertJob(created);
      showToast(`Clip exported (${formatLabel(state.clipFormat)})`);
    } catch (err) {
      showToast(`Clip export failed: ${err}`);
    } finally {
      btnExportClip.disabled = false;
      btnExportClip.textContent = "Export Clip";
    }
  });

  // ================================================================
  // Custom Frosted Right-Click Context Menu on Cards
  // ================================================================
  function hideContextMenu() {
    contextMenu.classList.add("hidden");
    contextMenu.innerHTML = "";
  }

  function showCardContextMenu(e, job) {
    e.preventDefault();
    const p = playablePathFor(job);
    const items = [];

    if (p) {
      items.push(`<button type="button" class="ctx-item" data-ctx="play">
        <svg class="ico ico-sm"><use href="#ph-play-fill"/></svg><span>Play / Pause</span>
      </button>`);
      if (IS_ANDROID) {
        items.push(`<button type="button" class="ctx-item" data-ctx="share-file">
          <svg class="ico ico-sm"><use href="#ph-arrow-square-out"/></svg><span>Share Audio File</span>
        </button>`);
      } else {
        items.push(`<button type="button" class="ctx-item" data-ctx="copy-file">
          <svg class="ico ico-sm"><use href="#ph-file-audio"/></svg><span>Copy Audio File (${MOD_KEY}+V)</span>
        </button>`);
      }
    }

    if (job.output_path && !IS_ANDROID) {
      items.push(`<button type="button" class="ctx-item" data-ctx="open">
        <svg class="ico ico-sm"><use href="#ph-folder-open"/></svg><span>Show in ${FILE_MANAGER}</span>
      </button>`);
    } else if (IS_ANDROID) {
      items.push(`<button type="button" class="ctx-item" data-ctx="open-android-dl">
        <svg class="ico ico-sm"><use href="#ph-folder-open"/></svg><span>Open Download/BaD</span>
      </button>`);
    }

    if (p) {
      items.push(`<div class="ctx-divider"></div>`);
      items.push(`<div class="ctx-convert-row">
        <span class="ctx-convert-label"><svg class="ico ico-xs"><use href="#ph-arrows-left-right"/></svg>Convert</span>
        <div class="ctx-convert-pills">
          <button type="button" class="ctx-fmt-pill" data-ctx="reconvert" data-fmt="wav">WAV</button>
          <button type="button" class="ctx-fmt-pill" data-ctx="reconvert" data-fmt="mp3_128">128k</button>
          <button type="button" class="ctx-fmt-pill" data-ctx="reconvert" data-fmt="mp3_320">320k</button>
          <button type="button" class="ctx-fmt-pill" data-ctx="reconvert" data-fmt="ogg">OGG</button>
        </div>
      </div>`);
    }

    items.push(`<div class="ctx-divider"></div>`);
    if (job.url && /^https?:\/\//i.test(job.url)) {
      items.push(`<button type="button" class="ctx-item" data-ctx="copy-url">
        <svg class="ico ico-sm"><use href="#ph-link-simple"/></svg><span>Copy Source Link</span>
      </button>`);
      if (!isJobActive(job)) {
        items.push(`<button type="button" class="ctx-item" data-ctx="retry">
          <svg class="ico ico-sm"><use href="#ph-arrows-clockwise"/></svg><span>Redownload</span>
        </button>`);
      }
    }
    items.push(`<button type="button" class="ctx-item danger" data-ctx="remove">
      <svg class="ico ico-sm"><use href="#ph-trash"/></svg><span>Remove from Queue</span>
    </button>`);

    contextMenu.innerHTML = items.join("");
    contextMenu.dataset.jobId = job.id;
    contextMenu.classList.remove("hidden");

    const mw = contextMenu.offsetWidth || 220;
    const mh = contextMenu.offsetHeight || 200;
    const left = Math.min(e.clientX, window.innerWidth - mw - 10);
    const top = Math.min(e.clientY, window.innerHeight - mh - 10);
    contextMenu.style.left = `${Math.max(8, left)}px`;
    contextMenu.style.top = `${Math.max(8, top)}px`;
  }

  queueList.addEventListener("contextmenu", (e) => {
    const card = e.target.closest(".job-card");
    if (!card) return;
    const job = state.jobs.find((j) => j.id === card.dataset.id);
    if (job) showCardContextMenu(e, job);
  });

  contextMenu.addEventListener("click", async (e) => {
    const btn = e.target.closest("[data-ctx]");
    if (!btn) return;
    const jobId = contextMenu.dataset.jobId;
    const job = state.jobs.find((j) => j.id === jobId);
    const act = btn.dataset.ctx;
    hideContextMenu();
    if (!job) return;

    if (act === "play") {
      togglePlayJob(job.id);
    } else if (act === "share-file") {
      const p = playablePathFor(job);
      if (p && window.BaDAndroid) {
        window.BaDAndroid.shareFile(p);
      }
    } else if (act === "open-android-dl") {
      if (window.BaDAndroid) window.BaDAndroid.openDownloadsFolder();
    } else if (act === "copy-file") {
      const p = playablePathFor(job);
      if (p) {
        invoke("copy_file_to_clipboard", { path: p })
          .then(() => showToast(`Audio file copied — paste anywhere with ${MOD_KEY}+V`))
          .catch((err) => showToast(`Copy failed: ${err}`));
      }
    } else if (act === "open") {
      invoke("open_path_in_os", { path: job.output_path }).catch((err) => showToast(`${err}`));
    } else if (act === "reconvert") {
      const p = playablePathFor(job);
      const fmt = btn.dataset.fmt;
      if (p && fmt) {
        showToast(`Converting locally to ${formatLabel(fmt)}...`);
        try {
          const created = await invoke("reconvert_local_file", {
            request: { source_path: p, format: fmt, title: job.title },
          });
          upsertJob(created);
          showToast(`Converted to ${formatLabel(fmt)}`);
        } catch (err) {
          showToast(`Convert failed: ${err}`);
        }
      }
    } else if (act === "copy-url") {
      navigator.clipboard.writeText(job.url).then(() => showToast("Link copied")).catch(() => {});
    } else if (act === "retry") {
      invoke("retry_job", { jobId: job.id }).then((u) => u && upsertJob(u)).catch(() => {});
    } else if (act === "remove") {
      removeJobWithAnimation(job.id);
    }
  });

  // ================================================================
  // Drag-to-Reorder for Queued Cards
  // ================================================================
  queueList.addEventListener("dragstart", (e) => {
    const card = e.target.closest(".job-card[draggable='true']");
    if (!card) return;
    state.dragJobId = card.dataset.id;
    card.classList.add("dragging");
    e.dataTransfer.effectAllowed = "move";
    e.dataTransfer.setData("text/plain", card.dataset.id);
  });

  queueList.addEventListener("dragover", (e) => {
    if (!state.dragJobId) return;
    const card = e.target.closest(".job-card");
    if (!card || card.dataset.id === state.dragJobId) return;
    e.preventDefault();
    queueList.querySelectorAll(".job-card.drag-over").forEach((el) => el.classList.remove("drag-over"));
    card.classList.add("drag-over");
  });

  queueList.addEventListener("dragend", () => {
    state.dragJobId = null;
    queueList.querySelectorAll(".job-card.dragging, .job-card.drag-over").forEach((el) => {
      el.classList.remove("dragging", "drag-over");
    });
  });

  queueList.addEventListener("drop", async (e) => {
    if (!state.dragJobId) return;
    const targetCard = e.target.closest(".job-card");
    if (!targetCard || targetCard.dataset.id === state.dragJobId) return;
    e.preventDefault();
    e.stopPropagation();

    const targetIdx = state.jobs.findIndex((j) => j.id === targetCard.dataset.id);
    const draggedId = state.dragJobId;
    state.dragJobId = null;
    queueList.querySelectorAll(".job-card.dragging, .job-card.drag-over").forEach((el) => {
      el.classList.remove("dragging", "drag-over");
    });

    if (targetIdx >= 0) {
      try {
        state.jobs = await invoke("reorder_job", { jobId: draggedId, targetIndex: targetIdx });
        renderJobs();
      } catch {}
    }
  });

  function removeJobWithAnimation(id) {
    if (state.nowPlaying && state.nowPlaying.jobId === id) {
      previewAudio.pause();
      state.isPlaying = false;
      state.nowPlaying = null;
      playerDock.classList.add("hidden");
    }
    const card = queueList.querySelector(`.job-card[data-id="${CSS.escape(id)}"]`);
    if (card) card.classList.add("exiting");
    setTimeout(async () => {
      await invoke("remove_job", { jobId: id }).catch(() => {});
      state.jobs = state.jobs.filter((j) => j.id !== id);
      cardSignatures.delete(id);
      renderJobs();
    }, 170);
  }

  // Clipboard Watch on Window Focus + Elastic Restore Animation
  async function checkClipboardForLinks() {
    if (!state.settings.clipboard_watch) return;
    try {
      const text = (await navigator.clipboard.readText()).trim();
      if (!text || text === state.lastClipboardChecked) return;
      state.lastClipboardChecked = text;
      const detected = await invoke("detect_links", { input: text });
      const supported = detected.filter((d) => d.supported);
      if (supported.length > 0 && !urlInput.value.includes(supported[0].url)) {
        state.pendingClipboardText = supported.map((d) => d.url).join("\n");
        clipBannerText.textContent =
          supported.length === 1
            ? `Copied ${platformName(supported[0].platform)} link ready to add`
            : `${supported.length} supported links found in clipboard`;
        clipBanner.classList.remove("hidden");
      }
    } catch {}
  }

  window.addEventListener("focus", () => {
    if (state.wasMinimized) {
      state.wasMinimized = false;
      windowFrame.classList.remove("anim-minimize");
      windowFrame.classList.add("anim-restore");
      setTimeout(() => windowFrame.classList.remove("anim-restore"), 300);
    }
    checkClipboardForLinks();
  });

  window.addEventListener("resize", () => {
    syncIndicators();
    if (state.nowPlaying) drawDockWaveform();
  });

  // Keyboard Shortcuts (Space Play/Pause, Arrows Seek, Esc Dismiss)
  document.addEventListener("keydown", (e) => {
    const tag = document.activeElement?.tagName;
    const typing = tag === "TEXTAREA" || tag === "INPUT";

    if (e.key === "Escape") {
      hideContextMenu();
      if (!secretModal.classList.contains("hidden")) {
        closeSecretModal();
        return;
      }
      if (!settingsPopover.classList.contains("hidden")) {
        settingsPopover.classList.add("hidden");
        btnSettings.classList.remove("active");
        btnSettings.setAttribute("aria-expanded", "false");
      } else if (state.clipMode) {
        state.clipMode = false;
        syncDockUI();
      }
      return;
    }

    if (typing) return;

    if (e.code === "Space" && state.nowPlaying) {
      e.preventDefault();
      toggleDockPlay();
    } else if (e.key === "ArrowLeft" && state.nowPlaying) {
      e.preventDefault();
      seekRelative(-5);
    } else if (e.key === "ArrowRight" && state.nowPlaying) {
      e.preventDefault();
      seekRelative(5);
    }
  });

  // Composer Events
  urlInput.addEventListener("input", analyzeInput);
  urlInput.addEventListener("keydown", (e) => {
    if ((e.ctrlKey || e.metaKey) && e.key === "Enter" && !btnDownload.disabled) {
      e.preventDefault();
      btnDownload.click();
    }
  });

  btnPaste.addEventListener("click", async () => {
    try {
      const text = await navigator.clipboard.readText();
      if (text && text.trim()) {
        const existing = urlInput.value.trim();
        urlInput.value = existing ? `${existing}\n${text.trim()}` : text.trim();
        await analyzeInput();
      } else {
        showToast("Clipboard is empty");
      }
    } catch {
      showToast("Use Ctrl+V to paste links");
    }
  });

  btnImportTxt.addEventListener("click", async () => {
    try {
      const selected = await dialog.open({
        multiple: false,
        title: "Import Links File",
        filters: [{ name: "Text / Playlist Files", extensions: ["txt", "csv", "m3u", "m3u8"] }],
      });
      if (selected && typeof selected === "string") {
        const content = await invoke("read_links_file", { path: selected });
        const existing = urlInput.value.trim();
        urlInput.value = existing ? `${existing}\n${content.trim()}` : content.trim();
        await analyzeInput();
        showToast("Links imported");
      }
    } catch (err) {
      showToast(`Import failed: ${err}`);
    }
  });

  btnClearInput.addEventListener("click", () => {
    urlInput.value = "";
    analyzeInput();
    urlInput.focus();
  });

  btnClipAdd.addEventListener("click", () => {
    if (state.pendingClipboardText) {
      const existing = urlInput.value.trim();
      urlInput.value = existing ? `${existing}\n${state.pendingClipboardText}` : state.pendingClipboardText;
      analyzeInput();
    }
    clipBanner.classList.add("hidden");
  });

  btnClipDismiss.addEventListener("click", () => clipBanner.classList.add("hidden"));

  segButtons.forEach((btn) => btn.addEventListener("click", () => setFormat(btn.dataset.format)));

  tabButtons.forEach((btn) => {
    btn.addEventListener("click", () => {
      state.filter = btn.dataset.filter;
      tabButtons.forEach((b) => b.classList.toggle("active", b === btn));
      syncIndicators();
      renderJobs();
    });
  });

  queueSearch.addEventListener("input", () => {
    state.search = queueSearch.value;
    renderJobs();
  });

  btnDownload.addEventListener("click", async () => {
    if (isSecretKeyword(urlInput.value)) {
      urlInput.value = "";
      analyzeInput();
      openSecretModal();
      return;
    }

    const urls = state.detectedLinks.map((l) => l.url);
    if (!urls.length) return;

    btnDownload.disabled = true;
    try {
      const created = await invoke("enqueue_downloads", {
        request: { urls, format: state.selectedFormat },
      });
      const newIds = new Set(created.map((j) => j.id));
      for (const job of created.reverse()) {
        const idx = state.jobs.findIndex((j) => j.id === job.id);
        if (idx >= 0) state.jobs[idx] = job;
        else state.jobs.unshift(job);
      }
      renderJobs(newIds);
      urlInput.value = "";
      analyzeInput();
      showToast(created.length === 1 ? "Added to queue" : `Added ${created.length} links to queue`);
    } catch (err) {
      showToast(`Error: ${err}`);
      btnDownload.disabled = false;
    }
  });

  // Delegated Queue Actions
  queueList.addEventListener("click", async (e) => {
    const btn = e.target.closest("button[data-action]");
    if (!btn) return;
    const action = btn.dataset.action;

    if (action === "toggle-play") {
      togglePlayJob(btn.dataset.id);
    } else if (action === "card-menu") {
      e.stopPropagation();
      const job = state.jobs.find((j) => j.id === btn.dataset.id);
      if (job) {
        const rect = btn.getBoundingClientRect();
        showCardContextMenu({ preventDefault() {}, clientX: rect.left - 180, clientY: rect.bottom + 6 }, job);
      }
    } else if (action === "play-track") {
      togglePlayTrackFromJob(btn.dataset.id, Number(btn.dataset.trackIdx));
    } else if (action === "toggle-tracks") {
      const id = btn.dataset.id;
      if (state.expandedJobs.has(id)) state.expandedJobs.delete(id);
      else state.expandedJobs.add(id);
      renderJobs();
    } else if (action === "open") {
      invoke("open_path_in_os", { path: btn.dataset.path }).catch((err) => showToast(`${err}`));
    } else if (action === "cancel") {
      invoke("cancel_job", { jobId: btn.dataset.id }).catch(() => {});
    } else if (action === "retry") {
      try {
        const updated = await invoke("retry_job", { jobId: btn.dataset.id });
        if (updated) upsertJob(updated);
      } catch (err) {
        showToast(`Retry failed: ${err}`);
      }
    } else if (action === "bug") {
      const job = state.jobs.find((j) => j.id === btn.dataset.id);
      if (!job) return;
      try {
        const report = await invoke("format_bug_report", { job });
        await navigator.clipboard.writeText(report);
        showToast(`Bug report copied — paste to Discord ${DISCORD_HANDLE}`);
      } catch (err) {
        showToast(`Could not copy bug report: ${err}`);
      }
    } else if (action === "remove") {
      removeJobWithAnimation(btn.dataset.id);
    }
  });

  btnCancelAll.addEventListener("click", async () => {
    await invoke("cancel_all").catch(() => {});
    showToast("Cancelling active downloads");
  });

  btnRetryFailed.addEventListener("click", async () => {
    try {
      const retried = await invoke("retry_all_failed");
      for (const j of retried) upsertJob(j);
      if (retried.length) showToast(`Retrying ${retried.length} items`);
    } catch (err) {
      showToast(`Retry failed: ${err}`);
    }
  });

  btnCopyFailed.addEventListener("click", async () => {
    const failedUrls = state.jobs.filter((j) => j.status === "failed").map((j) => j.url);
    if (!failedUrls.length) return;
    navigator.clipboard.writeText(failedUrls.join("\n"))
      .then(() => showToast(`Copied ${failedUrls.length} failed link(s)`))
      .catch(() => showToast("Clipboard unavailable"));
  });

  btnOpenFailed.addEventListener("click", () => {
    invoke("open_output_folder", { subfolder: "not_downloaded" }).catch((err) => showToast(`${err}`));
  });

  btnClearFinished.addEventListener("click", async () => {
    try {
      if (state.nowPlaying) {
        previewAudio.pause();
        state.isPlaying = false;
        state.nowPlaying = null;
        playerDock.classList.add("hidden");
      }
      state.jobs = await invoke("clear_finished");
      cardSignatures.clear();
      renderJobs();
    } catch {}
  });

  // Folder & Settings Popover
  btnChooseDir.addEventListener("click", async () => {
    if (IS_ANDROID) {
      if (window.BaDAndroid) window.BaDAndroid.openDownloadsFolder();
      showToast("Saved to Download/BaD/");
      return;
    }
    try {
      const selected = await dialog.open({
        directory: true,
        multiple: false,
        defaultPath: state.settings.output_dir || undefined,
        title: "Select Output Folder",
      });
      if (selected && typeof selected === "string") {
        state.settings.output_dir = selected;
        await saveSettings();
        showToast("Output folder updated");
      }
    } catch (err) {
      showToast(`Folder selection failed: ${err}`);
    }
  });

  btnOpenDir.addEventListener("click", () => {
    if (IS_ANDROID) {
      if (window.BaDAndroid) window.BaDAndroid.openDownloadsFolder();
      return;
    }
    invoke("open_output_folder", { subfolder: "downloaded" }).catch((err) => showToast(`${err}`));
  });

  btnSettings.addEventListener("click", (e) => {
    e.stopPropagation();
    hideContextMenu();
    const isHidden = settingsPopover.classList.toggle("hidden");
    btnSettings.classList.toggle("active", !isHidden);
    btnSettings.setAttribute("aria-expanded", String(!isHidden));
  });

  document.addEventListener("click", (e) => {
    if (!contextMenu.classList.contains("hidden") && !contextMenu.contains(e.target)) {
      hideContextMenu();
    }
    if (!settingsPopover.classList.contains("hidden") && !settingsPopover.contains(e.target) && e.target !== btnSettings) {
      settingsPopover.classList.add("hidden");
      btnSettings.classList.remove("active");
      btnSettings.setAttribute("aria-expanded", "false");
    }
  });

  const bindMiniSeg = (id, key, transform = (v) => v, onAfter = null) => {
    document.getElementById(id).addEventListener("click", (e) => {
      const btn = e.target.closest(".mini-seg-btn");
      if (!btn) return;
      state.settings[key] = transform(btn.dataset.val);
      if (onAfter) onAfter();
      saveSettings();
    });
  };

  bindMiniSeg("seg-glass", "glass_mode", (v) => v, () => applyAppearance(true));
  bindMiniSeg("seg-theme", "theme_mode", (v) => v, () => applyAppearance(true));
  bindMiniSeg("seg-concurrency", "concurrency", Number);
  bindMiniSeg("seg-samplerate", "sample_rate");
  bindMiniSeg("seg-naming", "filename_template");
  bindMiniSeg("seg-duplicate", "duplicate_mode");

  optNormalize.addEventListener("change", () => {
    state.settings.normalize_volume = optNormalize.checked;
    saveSettings();
  });
  optTrimSilence.addEventListener("change", () => {
    state.settings.trim_silence = optTrimSilence.checked;
    saveSettings();
  });
  optPreferOpus.addEventListener("change", () => {
    state.settings.prefer_opus = optPreferOpus.checked;
    saveSettings();
  });
  optClipboard.addEventListener("change", () => {
    state.settings.clipboard_watch = optClipboard.checked;
    saveSettings();
  });
  optTray.addEventListener("change", () => {
    state.settings.minimize_to_tray = optTray.checked;
    saveSettings();
  });

  // Quick Theme Button
  btnTheme.addEventListener("click", () => {
    const darkNow = resolveEffectiveDark();
    state.settings.theme_mode = darkNow ? "light" : "dark";
    applyAppearance(true);
    saveSettings();
  });

  // Elastic Window Controls (Minimize, Maximize, Close)
  function triggerMinimize() {
    state.wasMinimized = true;
    windowFrame.classList.add("anim-minimize");
    setTimeout(() => {
      invoke("window_minimize").catch(() => {});
    }, 155);
  }

  function triggerClose() {
    windowFrame.classList.add("anim-close");
    setTimeout(() => {
      invoke("graceful_close").catch(() => {});
    }, 130);
  }

  winMin.addEventListener("click", triggerMinimize);
  macMin.addEventListener("click", triggerMinimize);

  async function toggleMaximizeAnimated() {
    windowFrame.classList.remove("anim-zoom");
    void windowFrame.offsetWidth;
    windowFrame.classList.add("anim-zoom");
    try {
      const isMax = await invoke("window_toggle_maximize");
      state.isMaximized = isMax;
      windowFrame.classList.toggle("maximized", isMax);
      iconMax.classList.toggle("hidden", isMax);
      iconRestore.classList.toggle("hidden", !isMax);
      setTimeout(() => {
        syncIndicators();
        if (state.nowPlaying) drawDockWaveform();
      }, 60);
    } catch {}
  }

  winMax.addEventListener("click", toggleMaximizeAnimated);
  macMax.addEventListener("click", toggleMaximizeAnimated);
  titlebar.addEventListener("dblclick", (e) => {
    if (e.target.closest("button, .popover")) return;
    toggleMaximizeAnimated();
  });

  winClose.addEventListener("click", triggerClose);
  macClose.addEventListener("click", triggerClose);

  // Subtle footer SFX button & synced modal
  if (btnDontTouch && sfxAudio) {
    btnDontTouch.addEventListener("click", () => {
      btnDontTouch.classList.remove("boop");
      void btnDontTouch.offsetWidth;
      btnDontTouch.classList.add("boop");
      try {
        sfxAudio.pause();
        sfxAudio.currentTime = 0;
        sfxAudio.volume = 0.9;
        sfxAudio.play().catch(() => {});
      } catch {}
    });
  }

  btnSecretClose.addEventListener("click", closeSecretModal);
  secretModal.addEventListener("click", (e) => {
    if (e.target === secretModal) closeSecretModal();
  });

  // Footer
  btnCopyDiscord.addEventListener("click", async () => {
    try {
      await navigator.clipboard.writeText(DISCORD_HANDLE);
      showToast(`Copied Discord ${DISCORD_HANDLE}`);
    } catch {
      showToast(`Discord: ${DISCORD_HANDLE}`);
    }
  });

  btnSupport.addEventListener("click", async () => {
    try {
      await opener.openUrl(SUPPORT_URL);
    } catch {
      window.open(SUPPORT_URL, "_blank");
    }
  });

  // Drag & Drop (Browser URLs + Local .txt files)
  let dragDepth = 0;
  window.addEventListener("dragenter", (e) => {
    if (state.dragJobId) return;
    e.preventDefault();
    dragDepth++;
    dropOverlay.classList.remove("hidden");
  });
  window.addEventListener("dragover", (e) => {
    if (state.dragJobId) return;
    e.preventDefault();
  });
  window.addEventListener("dragleave", () => {
    if (state.dragJobId) return;
    dragDepth = Math.max(0, dragDepth - 1);
    if (dragDepth === 0) dropOverlay.classList.add("hidden");
  });
  window.addEventListener("drop", async (e) => {
    if (state.dragJobId) return;
    e.preventDefault();
    dragDepth = 0;
    dropOverlay.classList.add("hidden");

    const text = e.dataTransfer?.getData("text/uri-list") || e.dataTransfer?.getData("text/plain");
    if (text && text.trim()) {
      const existing = urlInput.value.trim();
      urlInput.value = existing ? `${existing}\n${text.trim()}` : text.trim();
      await analyzeInput();
      showToast("Dropped link(s) added");
      return;
    }

    const files = e.dataTransfer?.files;
    if (files && files.length > 0) {
      const f = files[0];
      if (/\.(txt|csv|m3u|m3u8)$/i.test(f.name)) {
        const content = await f.text();
        const existing = urlInput.value.trim();
        urlInput.value = existing ? `${existing}\n${content.trim()}` : content.trim();
        await analyzeInput();
        showToast(`Loaded links from ${f.name}`);
      }
    }
  });

  // Zero-White-Flash Spring Init
  async function init() {
    if (IS_MAC) {
      document.documentElement.classList.add("os-mac");
      macControls.classList.remove("hidden");
      winControls.classList.add("hidden");
      winSep.classList.add("hidden");
      urlInput.placeholder =
        "Paste one or multiple links — YouTube, SoundCloud, or Bandcamp (Cmd+Enter to start)";
    } else if (IS_ANDROID) {
      document.documentElement.classList.add("os-android");
      winControls.classList.add("hidden");
      winSep.classList.add("hidden");
      macControls.classList.add("hidden");
      urlInput.placeholder =
        "Paste one or multiple links — YouTube, SoundCloud, or Bandcamp";
    }

    await loadIconSprite();

    try {
      state.settings = await invoke("get_settings");
      syncSettingsUI();
      applyAppearance(true);
      setFormat(state.settings.default_format || "mp3_320", false);
    } catch {
      applyAppearance(true);
      syncIndicators();
    }

    try {
      state.jobs = await invoke("get_jobs");
      renderJobs();
    } catch {}

    await listen("job-updated", (event) => {
      if (event && event.payload) {
        upsertJob(event.payload);
      }
    });

    await listen("tauri://drag-enter", () => {
      if (!state.dragJobId) dropOverlay.classList.remove("hidden");
    });
    await listen("tauri://drag-leave", () => dropOverlay.classList.add("hidden"));
    await listen("tauri://drag-drop", async (ev) => {
      dropOverlay.classList.add("hidden");
      const paths = ev.payload?.paths || [];
      for (const p of paths) {
        if (/\.(txt|csv|m3u|m3u8)$/i.test(p)) {
          try {
            const content = await invoke("read_links_file", { path: p });
            const existing = urlInput.value.trim();
            urlInput.value = existing ? `${existing}\n${content.trim()}` : content.trim();
            await analyzeInput();
            showToast("Imported dropped link file");
          } catch {}
        }
      }
    });

    // Reveal native window after fonts, icons, and glass appearance are painted (zero white flash!)
    await invoke("show_window_ready").catch(() => {});
    requestAnimationFrame(() => {
      windowFrame.classList.add("reveal");
      syncIndicators();
    });
  }

  init();
})();
