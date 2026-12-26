// Zero-build embedded Web Drive UI served directly by the Worker at `/`.
// Supports login/register, library management, drag-and-drop file upload,
// folder creation, inline preview, download, rename/delete, WebDAV mount info,
// snapshot / per-file version history with one-click restore, and EN/ZH i18n.

import type { Env } from "./env";
import { LANG_COOKIE, type Lang } from "./i18n";

export function renderUi(_env: Env, initialLang: Lang = "en"): Response {
  const nonce = crypto.randomUUID().replace(/-/g, "");
  const isZh = initialLang === "zh";
  const htmlLang = isZh ? "zh-CN" : "en";
  const pageTitle = isZh ? "CloudCove 网盘" : "CloudCove Drive";

  const html = `<!doctype html>
<html lang="${htmlLang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>${pageTitle}</title>
<style>
:root{--bg:#f6f7f9;--card:#fff;--text:#1f2329;--muted:#646a73;--border:#e5e6eb;--accent:#2563eb;--accent-h:#1d4ed8;--danger:#dc2626;--hover:#f2f4f7;--shadow:0 2px 10px rgba(0,0,0,.06)}
@media(prefers-color-scheme:dark){:root{--bg:#121316;--card:#1b1d22;--text:#e6e8ec;--muted:#9aa0a9;--border:#2b2f38;--accent:#3b82f6;--accent-h:#60a5fa;--danger:#ef4444;--hover:#23262e;--shadow:0 2px 12px rgba(0,0,0,.35)}}
*{box-sizing:border-box}
body{margin:0;font:14px/1.55 -apple-system,BlinkMacSystemFont,"Segoe UI","PingFang SC","Hiragino Sans GB",sans-serif;background:var(--bg);color:var(--text)}
button,input{font:inherit;color:inherit}
button{cursor:pointer;border:1px solid var(--border);background:var(--card);border-radius:8px;padding:6px 12px;transition:.15s}
button:hover{background:var(--hover)}
button.primary{background:var(--accent);color:#fff;border-color:transparent}
button.primary:hover{background:var(--accent-h)}
button.danger{color:var(--danger);border-color:rgba(220,38,38,.35)}
button.sm{padding:4px 8px;font-size:12px}
.lang-btn{display:inline-flex;align-items:center;gap:4px;font-size:12px;padding:4px 9px}
.lang-btn .lang-opt{color:var(--muted);font-weight:400}
.lang-btn .lang-opt.on{color:var(--accent);font-weight:700}
.lang-btn .lang-sep{color:var(--border)}
.auth-lang{position:fixed;top:16px;right:20px;z-index:20}
input[type=text],input[type=password]{width:100%;padding:8px 10px;border:1px solid var(--border);border-radius:8px;background:var(--card);outline:none}
input:focus{border-color:var(--accent)}
.hidden{display:none!important}
.auth-wrap{min-height:100vh;display:flex;align-items:center;justify-content:center;padding:24px}
.auth-card{width:100%;max-width:380px;background:var(--card);border:1px solid var(--border);border-radius:14px;padding:28px;box-shadow:var(--shadow)}
.auth-card h1{margin:0 0 4px;font-size:22px}
.muted{color:var(--muted)}
.tabs{display:flex;gap:6px;margin:16px 0}
.tabs button{flex:1}
.tabs button.active{background:var(--accent);color:#fff;border-color:transparent}
.field{margin-bottom:12px}
.field label{display:block;font-size:12px;color:var(--muted);margin-bottom:4px}
.err{color:var(--danger);font-size:13px;min-height:20px;margin:6px 0}
.app{display:grid;grid-template-rows:56px 1fr;min-height:100vh}
header{display:flex;align-items:center;justify-content:space-between;padding:0 20px;background:var(--card);border-bottom:1px solid var(--border);gap:12px}
.brand{font-weight:700;font-size:16px;display:flex;align-items:center;gap:8px}
.badge{font-size:11px;padding:2px 7px;border-radius:99px;background:var(--hover);color:var(--muted);font-weight:500}
.header-right{display:flex;align-items:center;gap:10px;flex-wrap:wrap}
.quota{font-size:12px;color:var(--muted);display:flex;align-items:center;gap:8px}
.bar{width:96px;height:6px;background:var(--border);border-radius:99px;overflow:hidden}
.bar>i{display:block;height:100%;background:var(--accent);width:0%}
.main{display:grid;grid-template-columns:250px 1fr;min-height:0}
@media(max-width:760px){.main{grid-template-columns:1fr}}
aside{background:var(--card);border-right:1px solid var(--border);padding:14px;display:flex;flex-direction:column;gap:10px}
.side-head{display:flex;align-items:center;justify-content:space-between}
.lib-list{display:flex;flex-direction:column;gap:4px}
.lib-item{display:flex;align-items:center;justify-content:space-between;padding:8px 10px;border-radius:8px;cursor:pointer;gap:6px}
.lib-item:hover{background:var(--hover)}
.lib-item.active{background:rgba(37,99,235,.12);color:var(--accent);font-weight:600}
.lib-name{overflow:hidden;text-overflow:ellipsis;white-space:nowrap;flex:1}
.content{padding:18px 22px;display:flex;flex-direction:column;gap:12px;min-width:0}
.toolbar{display:flex;align-items:center;justify-content:space-between;gap:10px;flex-wrap:wrap}
.crumbs{display:flex;align-items:center;gap:4px;flex-wrap:wrap;font-size:14px}
.crumbs a{color:var(--accent);text-decoration:none;cursor:pointer}
.crumbs a:hover{text-decoration:underline}
.actions{display:flex;gap:8px;flex-wrap:wrap;align-items:center}
.search-box{display:flex;align-items:center;gap:6px}
.search-input{width:190px;padding:4px 9px;border:1px solid var(--border);border-radius:8px;background:var(--card);font-size:12px;outline:none}
.search-input:focus{border-color:var(--accent)}
.search-banner{display:flex;align-items:center;justify-content:space-between;gap:10px;padding:8px 12px;border-radius:8px;background:rgba(37,99,235,.08);color:var(--accent);font-size:12.5px}
.sub-path{font-size:11.5px;color:var(--muted);margin-left:6px}
.dropzone{background:var(--card);border:1px solid var(--border);border-radius:12px;overflow:hidden;flex:1;min-height:260px;transition:.15s}
.dropzone.drag{border:2px dashed var(--accent);background:rgba(37,99,235,.05)}
table{width:100%;border-collapse:collapse}
th,td{padding:10px 14px;text-align:left;border-bottom:1px solid var(--border)}
th{font-size:12px;color:var(--muted);font-weight:600;background:var(--hover)}
tr:hover td{background:var(--hover)}
.name-cell{display:flex;align-items:center;gap:8px;cursor:pointer}
.row-actions{display:flex;gap:6px;justify-content:flex-end;white-space:nowrap}
.empty{padding:48px 20px;text-align:center;color:var(--muted)}
.toast{position:fixed;right:20px;bottom:20px;background:var(--text);color:var(--card);padding:10px 16px;border-radius:10px;box-shadow:var(--shadow);font-size:13px;z-index:50;max-width:360px}
dialog{border:1px solid var(--border);border-radius:14px;background:var(--card);color:var(--text);padding:20px;width:min(680px,92vw);max-height:84vh;overflow:auto;box-shadow:var(--shadow)}
dialog::backdrop{background:rgba(0,0,0,.45)}
.dlg-head{display:flex;align-items:center;justify-content:space-between;margin-bottom:12px}
.dlg-head h3{margin:0;font-size:16px}
pre.preview{white-space:pre-wrap;word-break:break-word;background:var(--hover);padding:14px;border-radius:8px;max-height:60vh;overflow:auto;font:13px/1.5 ui-monospace,Menlo,monospace}
img.preview{max-width:100%;max-height:60vh;border-radius:8px;display:block;margin:0 auto}
code.box{display:block;padding:10px;background:var(--hover);border-radius:8px;word-break:break-all;font:13px ui-monospace,Menlo,monospace;margin:8px 0}
.hist-row{display:flex;align-items:center;justify-content:space-between;padding:8px 0;border-bottom:1px solid var(--border);gap:10px}
</style>
</head>
<body>
<div id="authView" class="auth-wrap hidden">
  <button class="sm lang-btn auth-lang" id="btnLangAuth" type="button"></button>
  <div class="auth-card">
    <h1>CloudCove</h1>
    <p class="muted" id="authHint"></p>
    <div class="tabs" id="authTabs">
      <button id="tabLogin" class="active" type="button" data-i18n="tabLogin"></button>
      <button id="tabReg" type="button" data-i18n="tabReg"></button>
    </div>
    <form id="authForm">
      <div class="field"><label data-i18n="labelUsername"></label><input id="uName" type="text" autocomplete="username" required></div>
      <div class="field"><label data-i18n="labelPassword"></label><input id="uPass" type="password" autocomplete="current-password" required></div>
      <div class="field hidden" id="displayField"><label data-i18n="labelDisplayName"></label><input id="uDisp" type="text"></div>
      <div class="err" id="authErr"></div>
      <button class="primary" style="width:100%" type="submit" id="authSubmit"></button>
    </form>
  </div>
</div>

<div id="appView" class="app hidden">
  <header>
    <div class="brand">CloudCove <span class="badge" id="storageBadge">R2</span></div>
    <div class="header-right">
      <div class="quota"><span id="quotaText">0 B</span><span class="bar"><i id="quotaBar"></i></span></div>
      <button class="sm" id="btnDavInfo" type="button" data-i18n="btnDavInfo"></button>
      <span class="muted" id="userLabel"></span>
      <button class="sm" id="btnLogout" type="button" data-i18n="btnLogout"></button>
      <button class="sm lang-btn" id="btnLangApp" type="button"></button>
    </div>
  </header>
  <div class="main">
    <aside>
      <div class="side-head">
        <strong data-i18n="sideLibraries"></strong>
        <button class="sm primary" id="btnNewLib" type="button" data-i18n="btnNewLib"></button>
      </div>
      <div id="libList" class="lib-list"></div>
    </aside>
    <section class="content">
      <div class="toolbar">
        <div class="crumbs" id="crumbs"></div>
        <div class="actions" id="fileActions">
          <div class="search-box">
            <input type="search" id="searchInput" class="search-input">
            <button class="sm" id="btnSearch" type="button" data-i18n="btnSearch"></button>
            <button class="sm hidden" id="btnClearSearch" type="button" data-i18n="btnClearSearch"></button>
          </div>
          <input type="file" id="fileInput" multiple class="hidden">
          <button class="primary sm" id="btnUpload" type="button" data-i18n="btnUpload"></button>
          <button class="sm" id="btnMkdir" type="button" data-i18n="btnMkdir"></button>
          <button class="sm" id="btnLibHistory" type="button" data-i18n="btnLibHistory"></button>
          <button class="sm" id="btnRefresh" type="button" data-i18n="btnRefresh"></button>
        </div>
      </div>
      <div id="searchBanner" class="search-banner hidden">
        <span id="searchSummary"></span>
        <button class="sm" id="btnBannerClear" type="button" data-i18n="btnClearSearch"></button>
      </div>
      <div class="dropzone" id="dropzone">
        <table>
          <thead><tr><th data-i18n="thName"></th><th style="width:110px" data-i18n="thSize"></th><th style="width:160px" data-i18n="thMtime"></th><th style="width:220px;text-align:right" data-i18n="thActions"></th></tr></thead>
          <tbody id="fileBody"></tbody>
        </table>
      </div>
    </section>
  </div>
</div>

<dialog id="modal">
  <div class="dlg-head"><h3 id="modalTitle"></h3><button class="sm" id="modalClose" type="button" data-i18n="modalClose"></button></div>
  <div id="modalBody"></div>
</dialog>
<div id="toast" class="toast hidden"></div>

<script nonce="${nonce}">
const $ = (id) => document.getElementById(id);
const LANG_KEY = "${LANG_COOKIE}";
const SERVER_LANG = "${initialLang}";

const I18N = {
  en: {
    pageTitle: "CloudCove Drive",
    htmlLang: "en",
    locale: "en-US",
    switchLangTitle: "Switch to 简体中文",
    authHint: "Private cloud drive powered by Cloudflare R2 / DO / D1",
    authHintBootstrap: "First launch: public registration will close automatically after creating your account",
    tabLogin: "Sign in",
    tabReg: "Register",
    labelUsername: "Username",
    labelPassword: "Password (at least 6 chars)",
    labelDisplayName: "Display name (optional)",
    btnSignIn: "Sign in",
    btnCreateAccount: "Create account",
    btnDavInfo: "WebDAV",
    btnLogout: "Sign out",
    sideLibraries: "Libraries",
    btnNewLib: "+ New",
    selectOrCreateLib: "Select or create a library",
    selectOrCreateLibLeft: "Select or create a library on the left",
    btnUpload: "Upload",
    btnMkdir: "New folder",
    btnLibHistory: "Snapshots",
    btnRefresh: "Refresh",
    searchPlaceholder: "Search files...",
    btnSearch: "Search",
    btnClearSearch: "Clear",
    searchSummary: 'Search results for "{q}" ({count})',
    searchSummaryTruncated: 'Search results for "{q}" (first {count} matches)',
    searchEmpty: 'No files or folders matching "{q}"',
    thName: "Name",
    thSize: "Size",
    thMtime: "Modified",
    thActions: "Actions",
    modalClose: "Close",
    requestFailed: "Request failed ({status})",
    davTitle: "WebDAV Connection",
    davDesc: "Enter the URL below in macOS Finder (Go → Connect to Server), Windows Explorer, or rclone, and sign in with your username and password:",
    davCopyAll: "Copy all-libraries URL",
    davCopiedAll: "WebDAV URL copied",
    davSingleDesc: "Mount current library only ({name}):",
    davCopySingle: "Copy current library URL",
    davCopiedSingle: "Library WebDAV URL copied",
    noLibs: "No libraries yet — click + New above",
    btnRenameShort: "Rename",
    btnDeleteShort: "Del",
    promptRenameLib: "Enter new library name",
    toastRenamed: "Renamed",
    confirmDeleteLib: 'Delete library "{name}"?',
    toastDeletedLib: "Library deleted",
    promptNewLib: "New library name (e.g. Work Docs, Photos)",
    toastLibCreated: "Library created",
    emptyFolder: "Empty folder — click Upload or drag files here",
    btnDownload: "Download",
    btnHistory: "History",
    btnRename: "Rename",
    btnDelete: "Delete",
    promptNewName: "New name",
    confirmDeleteItem: 'Delete "{name}"?',
    toastDeleted: "Deleted",
    errReadFailed: "Failed to read file",
    toastHashing: "Hashing {name} ({pct}%)",
    toastUploadingChunks: "Uploading {name} ({done}/{total} · {pct}%)",
    toastCommitting: "Committing {name}...",
    toastTooLarge: "{name} upload failed: file exceeds maximum size ({max})",
    toastUploading: "Uploading {name}...",
    toastUploadFailed: "{name} upload failed: {err}",
    toastUploadDone: "Upload complete",
    promptNewFolder: "New folder name",
    toastFolderCreated: "Folder created",
    snapshotsTitle: "Library Snapshots — {name}",
    noCommits: "No commits yet",
    noMessage: "(no message)",
    btnRestoreSnapshot: "Restore",
    confirmRestore: "Restore entire library to snapshot #{seq}? (Creates a new commit without losing history)",
    toastRestored: "Restored to snapshot #{seq}",
    fileHistoryTitle: "File History — {path}",
    noVersions: "No versions yet",
    statusDeleted: "Deleted",
    btnDownloadVersion: "Download",
  },
  zh: {
    pageTitle: "CloudCove 网盘",
    htmlLang: "zh-CN",
    locale: "zh-CN",
    switchLangTitle: "Switch to English",
    authHint: "基于 Cloudflare R2 / DO / D1 的私有云盘",
    authHintBootstrap: "首次启动：创建你的个人账号后将自动关闭公开注册",
    tabLogin: "登录",
    tabReg: "注册",
    labelUsername: "用户名",
    labelPassword: "密码（至少 6 位）",
    labelDisplayName: "显示名称（可选）",
    btnSignIn: "登录",
    btnCreateAccount: "创建账号",
    btnDavInfo: "WebDAV 挂载",
    btnLogout: "退出",
    sideLibraries: "资料库",
    btnNewLib: "+ 新建",
    selectOrCreateLib: "请选择或新建一个资料库",
    selectOrCreateLibLeft: "请先在左侧选择或创建一个资料库",
    btnUpload: "上传文件",
    btnMkdir: "新建文件夹",
    btnLibHistory: "快照历史",
    btnRefresh: "刷新",
    searchPlaceholder: "搜索文件名...",
    btnSearch: "搜索",
    btnClearSearch: "清除",
    searchSummary: "搜索「{q}」的结果（共 {count} 项）",
    searchSummaryTruncated: "搜索「{q}」的结果（仅显示前 {count} 项）",
    searchEmpty: "未找到包含「{q}」的文件或文件夹",
    thName: "名称",
    thSize: "大小",
    thMtime: "修改时间",
    thActions: "操作",
    modalClose: "关闭",
    requestFailed: "请求失败 ({status})",
    davTitle: "WebDAV 挂载信息",
    davDesc: "在 macOS Finder（前往 → 连接服务器）、Windows 资源管理器或 rclone 中填入下方地址，使用当前账号的用户名与密码登录：",
    davCopyAll: "复制全部资料库地址",
    davCopiedAll: "已复制 WebDAV 地址",
    davSingleDesc: "仅挂载当前资料库（{name}）：",
    davCopySingle: "复制当前资料库地址",
    davCopiedSingle: "已复制当前资料库地址",
    noLibs: "暂无资料库，点击右上角新建",
    btnRenameShort: "改名",
    btnDeleteShort: "删",
    promptRenameLib: "输入新的资料库名称",
    toastRenamed: "已重命名",
    confirmDeleteLib: "确定删除资料库「{name}」吗？",
    toastDeletedLib: "已删除资料库",
    promptNewLib: "新建资料库名称（例如：工作文档、照片备份）",
    toastLibCreated: "资料库已创建",
    emptyFolder: "空文件夹 —— 点击「上传文件」或直接将文件拖拽到此区域",
    btnDownload: "下载",
    btnHistory: "历史",
    btnRename: "重命名",
    btnDelete: "删除",
    promptNewName: "新名称",
    confirmDeleteItem: "确定删除「{name}」吗？",
    toastDeleted: "已删除",
    errReadFailed: "读取失败",
    toastHashing: "正在校验 {name} ({pct}%)",
    toastUploadingChunks: "正在上传 {name} ({done}/{total} · {pct}%)",
    toastCommitting: "正在提交 {name}...",
    toastTooLarge: "{name} 上传失败：文件超过最大限制 ({max})",
    toastUploading: "正在上传 {name}...",
    toastUploadFailed: "{name} 上传失败：{err}",
    toastUploadDone: "上传完成",
    promptNewFolder: "新建文件夹名称",
    toastFolderCreated: "文件夹已创建",
    snapshotsTitle: "资料库快照历史 — {name}",
    noCommits: "暂无提交记录",
    noMessage: "(无说明)",
    btnRestoreSnapshot: "恢复到此快照",
    confirmRestore: "将整个资料库恢复到快照 #{seq}？（会生成新提交，不会丢失当前历史）",
    toastRestored: "已恢复至快照 #{seq}",
    fileHistoryTitle: "文件历史版本 — {path}",
    noVersions: "暂无历史版本",
    statusDeleted: "已删除",
    btnDownloadVersion: "下载此版本",
  },
};

function readSavedLang() {
  try {
    const v = localStorage.getItem(LANG_KEY);
    if (v === "en" || v === "zh") return v;
  } catch {}
  return null;
}

function persistLang(lang) {
  try { localStorage.setItem(LANG_KEY, lang); } catch {}
  document.cookie = LANG_KEY + "=" + lang + "; Path=/; Max-Age=31536000; SameSite=Lax";
}

const state = {
  lang: readSavedLang() || (SERVER_LANG === "zh" ? "zh" : "en"),
  mode: "login",
  me: null,
  libs: [],
  lib: null,
  path: "",
  items: [],
  searchQuery: "",
  searchTruncated: false,
  status: null,
  modalRenderer: null,
};

function t(key, vars) {
  let s = (I18N[state.lang] || I18N.en)[key] ?? I18N.en[key] ?? key;
  if (vars) {
    for (const [k, v] of Object.entries(vars)) s = s.replaceAll("{" + k + "}", String(v));
  }
  return s;
}

function updateLangButtons() {
  for (const id of ["btnLangAuth", "btnLangApp"]) {
    const btn = $(id);
    if (!btn) continue;
    btn.innerHTML = "";
    const en = document.createElement("span");
    en.className = "lang-opt" + (state.lang === "en" ? " on" : "");
    en.textContent = "EN";
    const sep = document.createElement("span");
    sep.className = "lang-sep";
    sep.textContent = "/";
    const zh = document.createElement("span");
    zh.className = "lang-opt" + (state.lang === "zh" ? " on" : "");
    zh.textContent = "中文";
    btn.append(en, sep, zh);
    btn.title = t("switchLangTitle");
    btn.setAttribute("aria-label", t("switchLangTitle"));
  }
}

function applyI18n() {
  document.documentElement.lang = t("htmlLang");
  document.title = t("pageTitle");
  document.querySelectorAll("[data-i18n]").forEach((el) => {
    el.textContent = t(el.getAttribute("data-i18n"));
  });
  $("authHint").textContent = state.status?.bootstrap ? t("authHintBootstrap") : t("authHint");
  $("authSubmit").textContent = state.mode === "login" ? t("btnSignIn") : t("btnCreateAccount");
  $("searchInput").placeholder = t("searchPlaceholder");
  updateLangButtons();
  renderLibs();
  renderFiles();
  if ($("modal").open && state.modalRenderer) state.modalRenderer();
}

function toggleLang() {
  state.lang = state.lang === "en" ? "zh" : "en";
  persistLang(state.lang);
  applyI18n();
}

$("btnLangAuth").onclick = toggleLang;
$("btnLangApp").onclick = toggleLang;

function fmtBytes(n) {
  if (!n) return "0 B";
  const u = ["B","KB","MB","GB","TB"];
  let i = 0; while (n >= 1024 && i < u.length - 1) { n /= 1024; i++; }
  return (i ? n.toFixed(1) : n) + " " + u[i];
}
function fmtTime(ms) { return ms ? new Date(ms).toLocaleString(t("locale"), { hour12: false }) : "-"; }
function toast(msg, ms = 3000) {
  const el = $("toast"); el.textContent = msg; el.classList.remove("hidden");
  clearTimeout(el._tid);
  if (ms > 0) el._tid = setTimeout(() => el.classList.add("hidden"), ms);
}
async function api(url, opts = {}) {
  const headers = new Headers(opts.headers || {});
  if (!headers.has("Accept-Language")) {
    headers.set("Accept-Language", state.lang === "zh" ? "zh-CN" : "en");
  }
  const r = await fetch(url, { ...opts, headers });
  const ct = r.headers.get("Content-Type") || "";
  const data = ct.includes("application/json") ? await r.json().catch(() => null) : null;
  if (!r.ok) throw new Error(data?.error?.message || t("requestFailed", { status: r.status }));
  return data;
}
function showModal(titleFn, renderFn) {
  const render = () => {
    $("modalTitle").textContent = typeof titleFn === "function" ? titleFn() : titleFn;
    const body = $("modalBody"); body.innerHTML = "";
    renderFn(body);
  };
  state.modalRenderer = render;
  render();
  if (!$("modal").open) $("modal").showModal();
}
$("modalClose").onclick = () => { state.modalRenderer = null; $("modal").close(); };
$("modal").onclose = () => { state.modalRenderer = null; };

function setAuthMode(mode) {
  state.mode = mode;
  $("tabLogin").classList.toggle("active", mode === "login");
  $("tabReg").classList.toggle("active", mode === "register");
  $("displayField").classList.toggle("hidden", mode !== "register");
  $("authSubmit").textContent = mode === "login" ? t("btnSignIn") : t("btnCreateAccount");
  $("authErr").textContent = "";
}
$("tabLogin").onclick = () => setAuthMode("login");
$("tabReg").onclick = () => setAuthMode("register");

$("authForm").onsubmit = async (e) => {
  e.preventDefault();
  $("authErr").textContent = "";
  try {
    const body = { username: $("uName").value.trim(), password: $("uPass").value, kind: "web", device_name: "Web" };
    if (state.mode === "register") body.display_name = $("uDisp").value.trim();
    await api(state.mode === "login" ? "/v1/auth/login" : "/v1/auth/register", {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(body),
    });
    $("uPass").value = "";
    await loadApp();
  } catch (err) { $("authErr").textContent = err.message; }
};

$("btnLogout").onclick = async () => {
  await api("/v1/auth/logout", { method: "POST" }).catch(() => {});
  state.me = null; state.lib = null; state.items = []; state.searchQuery = ""; state.searchTruncated = false;
  $("searchInput").value = "";
  $("appView").classList.add("hidden");
  $("authView").classList.remove("hidden");
};

$("btnDavInfo").onclick = () => {
  const libPart = state.lib ? "/" + encodeURIComponent(state.lib.name) : "";
  showModal(() => t("davTitle"), (el) => {
    const p1 = document.createElement("p"); p1.textContent = t("davDesc");
    const c1 = document.createElement("code"); c1.className = "box"; c1.textContent = state.me.webdav_url;
    const b1 = document.createElement("button"); b1.className = "sm primary"; b1.textContent = t("davCopyAll");
    b1.onclick = () => { navigator.clipboard?.writeText(c1.textContent); toast(t("davCopiedAll")); };
    el.append(p1, c1, b1);
    if (state.lib) {
      const p2 = document.createElement("p"); p2.className = "muted"; p2.style.marginTop = "14px"; p2.textContent = t("davSingleDesc", { name: state.lib.name });
      const c2 = document.createElement("code"); c2.className = "box"; c2.textContent = state.me.webdav_url + libPart;
      const b2 = document.createElement("button"); b2.className = "sm"; b2.textContent = t("davCopySingle");
      b2.onclick = () => { navigator.clipboard?.writeText(c2.textContent); toast(t("davCopiedSingle")); };
      el.append(p2, c2, b2);
    }
  });
};

async function refreshMe() {
  state.me = await api("/v1/me");
  $("userLabel").textContent = state.me.user.display_name || state.me.user.username;
  $("storageBadge").textContent = state.me.storage === "r2" ? "R2" : "DO Blobs";
  const used = (state.me.usage.current || 0) + (state.me.usage.history || 0);
  const quota = state.me.usage.quota || 1;
  $("quotaText").textContent = fmtBytes(used) + " / " + fmtBytes(quota);
  $("quotaBar").style.width = Math.min(100, (used / quota) * 100).toFixed(1) + "%";
}

async function refreshLibs() {
  const data = await api("/v1/libraries");
  state.libs = data.libraries;
  if (state.lib) state.lib = state.libs.find((l) => l.id === state.lib.id) || null;
  if (!state.lib && state.libs.length) state.lib = state.libs[0];
  renderLibs();
  await refreshFiles();
}

function renderLibs() {
  const list = $("libList"); list.innerHTML = "";
  if (!state.libs.length) {
    const p = document.createElement("div"); p.className = "muted"; p.style.padding = "12px 4px"; p.textContent = t("noLibs");
    list.append(p); return;
  }
  for (const lib of state.libs) {
    const row = document.createElement("div");
    row.className = "lib-item" + (state.lib?.id === lib.id ? " active" : "");
    const name = document.createElement("span"); name.className = "lib-name"; name.textContent = "📁 " + lib.name;
    name.onclick = () => { state.lib = lib; state.path = ""; clearSearchState(); renderLibs(); refreshFiles(); };
    const ops = document.createElement("span");
    const ren = document.createElement("button"); ren.className = "sm"; ren.textContent = t("btnRenameShort");
    ren.onclick = async (e) => {
      e.stopPropagation();
      const next = prompt(t("promptRenameLib"), lib.name);
      if (!next || next.trim() === lib.name) return;
      try { await api("/v1/libraries/" + lib.id, { method: "PATCH", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name: next.trim() }) }); await refreshLibs(); toast(t("toastRenamed")); } catch (err) { toast(err.message); }
    };
    const del = document.createElement("button"); del.className = "sm danger"; del.textContent = t("btnDeleteShort");
    del.style.marginLeft = "4px";
    del.onclick = async (e) => {
      e.stopPropagation();
      if (!confirm(t("confirmDeleteLib", { name: lib.name }))) return;
      try { await api("/v1/libraries/" + lib.id, { method: "DELETE" }); if (state.lib?.id === lib.id) { state.lib = null; state.path = ""; clearSearchState(); } await refreshLibs(); await refreshMe(); toast(t("toastDeletedLib")); } catch (err) { toast(err.message); }
    };
    ops.append(ren, del); row.append(name, ops); list.append(row);
  }
}

$("btnNewLib").onclick = async () => {
  const name = prompt(t("promptNewLib"));
  if (!name || !name.trim()) return;
  try {
    const lib = await api("/v1/libraries", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name: name.trim() }) });
    state.lib = lib; state.path = ""; clearSearchState();
    await refreshLibs(); toast(t("toastLibCreated"));
  } catch (err) { toast(err.message); }
};

function clearSearchState() {
  state.searchQuery = "";
  state.searchTruncated = false;
  $("searchInput").value = "";
}

function parentDirOf(fullPath) {
  const idx = fullPath.lastIndexOf("/");
  return idx >= 0 ? fullPath.slice(0, idx) : "";
}

function renderCrumbs() {
  const el = $("crumbs"); el.innerHTML = "";
  if (!state.lib) { el.textContent = t("selectOrCreateLib"); return; }
  const root = document.createElement("a"); root.textContent = state.lib.name;
  root.onclick = () => { state.path = ""; clearSearchState(); refreshFiles(); };
  el.append(root);
  const segs = state.path ? state.path.split("/") : [];
  let acc = "";
  for (const s of segs) {
    acc = acc ? acc + "/" + s : s;
    const sep = document.createElement("span"); sep.textContent = " / "; sep.className = "muted";
    const link = document.createElement("a"); link.textContent = s;
    const target = acc;
    link.onclick = () => { state.path = target; clearSearchState(); refreshFiles(); };
    el.append(sep, link);
  }
}

function renderFiles() {
  renderCrumbs();
  const tbody = $("fileBody"); tbody.innerHTML = "";
  const hasLib = !!state.lib;
  const searching = hasLib && !!state.searchQuery;
  $("fileActions").classList.toggle("hidden", !hasLib);
  $("btnClearSearch").classList.toggle("hidden", !searching);
  $("searchBanner").classList.toggle("hidden", !searching);
  if (searching) {
    $("searchSummary").textContent = t(
      state.searchTruncated ? "searchSummaryTruncated" : "searchSummary",
      { q: state.searchQuery, count: state.items.length },
    );
  }
  if (!state.lib) {
    const tr = document.createElement("tr");
    const td = document.createElement("td"); td.colSpan = 4; td.className = "empty"; td.textContent = t("selectOrCreateLibLeft");
    tr.append(td); tbody.append(tr);
    return;
  }
  const sorted = [...state.items].sort((a, b) =>
    a.kind === b.kind
      ? (a.path || a.name).localeCompare(b.path || b.name)
      : a.kind === "dir"
        ? -1
        : 1,
  );
  if (!sorted.length) {
    const tr = document.createElement("tr");
    const td = document.createElement("td"); td.colSpan = 4; td.className = "empty";
    td.textContent = searching ? t("searchEmpty", { q: state.searchQuery }) : t("emptyFolder");
    tr.append(td); tbody.append(tr);
    return;
  }
  for (const it of sorted) {
    const fullPath = it.path || (state.path ? state.path + "/" + it.name : it.name);
    const parentDir = parentDirOf(fullPath);
    const tr = document.createElement("tr");
    const tdName = document.createElement("td");
    const wrap = document.createElement("div"); wrap.className = "name-cell";
    const label = document.createElement("span");
    label.textContent = (it.kind === "dir" ? "📁 " : "📄 ") + it.name;
    wrap.append(label);
    if (searching) {
      const sub = document.createElement("span");
      sub.className = "sub-path";
      sub.textContent = parentDir ? "/" + parentDir : "/";
      wrap.append(sub);
    }
    wrap.onclick = () => {
      if (it.kind === "dir") { state.path = fullPath; clearSearchState(); refreshFiles(); }
      else previewFile(fullPath, it.name);
    };
    tdName.append(wrap);

    const tdSize = document.createElement("td"); tdSize.textContent = it.kind === "dir" ? "-" : fmtBytes(it.size || 0);
    const tdTime = document.createElement("td"); tdTime.textContent = fmtTime(it.mtime);
    const tdOps = document.createElement("td");
    const ops = document.createElement("div"); ops.className = "row-actions";

    if (it.kind === "file") {
      const dl = document.createElement("button"); dl.className = "sm"; dl.textContent = t("btnDownload");
      dl.onclick = () => { location.href = "/v1/libraries/" + state.lib.id + "/fs/file?download=1&path=" + encodeURIComponent(fullPath); };
      const hi = document.createElement("button"); hi.className = "sm"; hi.textContent = t("btnHistory");
      hi.onclick = () => showFileHistory(fullPath);
      ops.append(dl, hi);
    }
    const ren = document.createElement("button"); ren.className = "sm"; ren.textContent = t("btnRename");
    ren.onclick = async () => {
      const nextName = prompt(t("promptNewName"), it.name);
      if (!nextName || nextName.trim() === it.name) return;
      const dst = parentDir ? parentDir + "/" + nextName.trim() : nextName.trim();
      try {
        await api("/v1/libraries/" + state.lib.id + "/fs/move", {
          method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ from: fullPath, to: dst }),
        });
        await refreshFiles(); toast(t("toastRenamed"));
      } catch (err) { toast(err.message); }
    };
    const del = document.createElement("button"); del.className = "sm danger"; del.textContent = t("btnDelete");
    del.onclick = async () => {
      if (!confirm(t("confirmDeleteItem", { name: it.name }))) return;
      try {
        await api("/v1/libraries/" + state.lib.id + "/fs/entry?path=" + encodeURIComponent(fullPath), { method: "DELETE" });
        await refreshFiles(); await refreshMe(); toast(t("toastDeleted"));
      } catch (err) { toast(err.message); }
    };
    ops.append(ren, del); tdOps.append(ops);
    tr.append(tdName, tdSize, tdTime, tdOps);
    tbody.append(tr);
  }
}

async function refreshFiles() {
  if (!state.lib) {
    state.items = [];
    renderFiles();
    return;
  }
  try {
    if (state.searchQuery) {
      const data = await api(
        "/v1/libraries/" + state.lib.id + "/fs/search?q=" + encodeURIComponent(state.searchQuery) + "&path=" + encodeURIComponent(state.path),
      );
      state.items = data.items;
      state.searchTruncated = !!data.truncated;
    } else {
      const data = await api("/v1/libraries/" + state.lib.id + "/fs/list?path=" + encodeURIComponent(state.path));
      state.items = data.items;
      state.searchTruncated = false;
    }
    renderFiles();
  } catch (err) { toast(err.message); }
}

function runSearch() {
  const q = $("searchInput").value.trim();
  state.searchQuery = q;
  state.searchTruncated = false;
  refreshFiles();
}
$("btnSearch").onclick = runSearch;
$("btnClearSearch").onclick = () => { clearSearchState(); refreshFiles(); };
$("btnBannerClear").onclick = () => { clearSearchState(); refreshFiles(); };
$("searchInput").onkeydown = (e) => {
  if (e.key === "Enter") { e.preventDefault(); runSearch(); }
  else if (e.key === "Escape") { clearSearchState(); refreshFiles(); }
};
$("searchInput").onsearch = () => {
  if (!$("searchInput").value.trim() && state.searchQuery) { clearSearchState(); refreshFiles(); }
};

async function previewFile(fullPath, name) {
  const url = "/v1/libraries/" + state.lib.id + "/fs/file?path=" + encodeURIComponent(fullPath);
  const ext = (name.split(".").pop() || "").toLowerCase();
  if (["png","jpg","jpeg","gif","webp","svg"].includes(ext)) {
    showModal(name, (el) => {
      const img = document.createElement("img"); img.className = "preview"; img.src = url;
      el.append(img);
    });
    return;
  }
  if (["txt","md","json","xml","csv","yaml","yml","js","ts","rs","py","css","html","log","toml","sh"].includes(ext)) {
    try {
      const r = await fetch(url);
      if (!r.ok) throw new Error(t("errReadFailed"));
      const text = await r.text();
      showModal(name, (el) => {
        const pre = document.createElement("pre"); pre.className = "preview"; pre.textContent = text.slice(0, 200000);
        el.append(pre);
      });
    } catch (err) { toast(err.message); }
    return;
  }
  location.href = url + "&download=1";
}

const SHA256_K = new Int32Array([
  0x428a2f98,0x71374491,0xb5c0fbcf,0xe9b5dba5,0x3956c25b,0x59f111f1,0x923f82a4,0xab1c5ed5,
  0xd807aa98,0x12835b01,0x243185be,0x550c7dc3,0x72be5d74,0x80deb1fe,0x9bdc06a7,0xc19bf174,
  0xe49b69c1,0xefbe4786,0x0fc19dc6,0x240ca1cc,0x2de92c6f,0x4a7484aa,0x5cb0a9dc,0x76f988da,
  0x983e5152,0xa831c66d,0xb00327c8,0xbf597fc7,0xc6e00bf3,0xd5a79147,0x06ca6351,0x14292967,
  0x27b70a85,0x2e1b2138,0x4d2c6dfc,0x53380d13,0x650a7354,0x766a0abb,0x81c2c92e,0x92722c85,
  0xa2bfe8a1,0xa81a664b,0xc24b8b70,0xc76c51a3,0xd192e819,0xd6990624,0xf40e3585,0x106aa070,
  0x19a4c116,0x1e376c08,0x2748774c,0x34b0bcb5,0x391c0cb3,0x4ed8aa4a,0x5b9cca4f,0x682e6ff3,
  0x748f82ee,0x78a5636f,0x84c87814,0x8cc70208,0x90befffa,0xa4506ceb,0xbef9a3f7,0xc67178f2,
]);
const TEXT_ENC = new TextEncoder();

function createSha256(prefix) {
  const H = new Int32Array([0x6a09e667,0xbb67ae85,0x3c6ef372,0xa54ff53a,0x510e527f,0x9b05688c,0x1f83d9ab,0x5be0cd19]);
  const W = new Int32Array(64);
  const buf = new Uint8Array(64);
  let pos = 0, len = 0;
  const compress = (d, o) => {
    for (let i = 0; i < 16; i++) {
      W[i] = (d[o + i * 4] << 24) | (d[o + i * 4 + 1] << 16) | (d[o + i * 4 + 2] << 8) | d[o + i * 4 + 3];
    }
    for (let i = 16; i < 64; i++) {
      const x = W[i - 15], y = W[i - 2];
      const s0 = ((x >>> 7) | (x << 25)) ^ ((x >>> 18) | (x << 14)) ^ (x >>> 3);
      const s1 = ((y >>> 17) | (y << 15)) ^ ((y >>> 19) | (y << 13)) ^ (y >>> 10);
      W[i] = (W[i - 16] + s0 + W[i - 7] + s1) | 0;
    }
    let a = H[0], b = H[1], c = H[2], d0 = H[3], e = H[4], f = H[5], g = H[6], h = H[7];
    for (let i = 0; i < 64; i++) {
      const S1 = ((e >>> 6) | (e << 26)) ^ ((e >>> 11) | (e << 21)) ^ ((e >>> 25) | (e << 7));
      const t1 = (h + S1 + ((e & f) ^ (~e & g)) + SHA256_K[i] + W[i]) | 0;
      const S0 = ((a >>> 2) | (a << 30)) ^ ((a >>> 13) | (a << 19)) ^ ((a >>> 22) | (a << 10));
      const t2 = (S0 + ((a & b) ^ (a & c) ^ (b & c))) | 0;
      h = g; g = f; f = e; e = (d0 + t1) | 0; d0 = c; c = b; b = a; a = (t1 + t2) | 0;
    }
    H[0] = (H[0] + a) | 0; H[1] = (H[1] + b) | 0; H[2] = (H[2] + c) | 0; H[3] = (H[3] + d0) | 0;
    H[4] = (H[4] + e) | 0; H[5] = (H[5] + f) | 0; H[6] = (H[6] + g) | 0; H[7] = (H[7] + h) | 0;
  };
  const update = (bytes) => {
    len += bytes.length;
    let off = 0;
    if (pos > 0) {
      const take = Math.min(64 - pos, bytes.length);
      buf.set(bytes.subarray(0, take), pos);
      pos += take; off += take;
      if (pos === 64) { compress(buf, 0); pos = 0; }
    }
    while (off + 64 <= bytes.length) { compress(bytes, off); off += 64; }
    if (off < bytes.length) { buf.set(bytes.subarray(off), 0); pos = bytes.length - off; }
  };
  const digest = () => {
    buf[pos++] = 0x80;
    if (pos > 56) { buf.fill(0, pos, 64); compress(buf, 0); pos = 0; }
    buf.fill(0, pos, 56);
    const hi = Math.floor(len / 0x20000000) >>> 0, lo = (len << 3) >>> 0;
    buf[56] = hi >>> 24; buf[57] = (hi >>> 16) & 255; buf[58] = (hi >>> 8) & 255; buf[59] = hi & 255;
    buf[60] = lo >>> 24; buf[61] = (lo >>> 16) & 255; buf[62] = (lo >>> 8) & 255; buf[63] = lo & 255;
    compress(buf, 0);
    let hex = "";
    for (let i = 0; i < 8; i++) hex += (H[i] >>> 0).toString(16).padStart(8, "0");
    return hex;
  };
  if (prefix) update(TEXT_ENC.encode(prefix));
  return { update, digest };
}

function hashObject(kind, bytes) {
  const h = createSha256(kind + String.fromCharCode(0));
  h.update(bytes);
  return h.digest();
}

async function putObjectWithRetry(sha, kind, bytes) {
  let lastErr;
  for (let attempt = 1; attempt <= 3; attempt++) {
    try {
      const r = await fetch("/v1/objects/" + sha, {
        method: "PUT",
        headers: {
          "CloudCove-Object": kind,
          "Content-Type": "application/octet-stream",
          "Accept-Language": state.lang === "zh" ? "zh-CN" : "en",
        },
        body: bytes,
      });
      if (r.ok) return;
      const ct = r.headers.get("Content-Type") || "";
      const data = ct.includes("application/json") ? await r.json().catch(() => null) : null;
      const msg = data?.error?.message || t("requestFailed", { status: r.status });
      if ((r.status === 429 || r.status >= 500) && attempt < 3) {
        const wait = Number(r.headers.get("Retry-After")) * 1000 || attempt * 800;
        await new Promise((res) => setTimeout(res, Math.min(wait, 10000)));
        continue;
      }
      throw new Error(msg);
    } catch (err) {
      lastErr = err;
      if (attempt < 3 && err instanceof TypeError) {
        await new Promise((res) => setTimeout(res, attempt * 800));
        continue;
      }
      throw err;
    }
  }
  throw lastErr;
}

async function uploadChunkedFile(file, target, chunkSize) {
  const totalChunks = Math.ceil(file.size / chunkSize);
  const whole = createSha256("blob" + String.fromCharCode(0));
  const chunkShas = [];
  const firstIndexBySha = new Map();

  for (let i = 0; i < totalChunks; i++) {
    const start = i * chunkSize;
    const end = Math.min(file.size, start + chunkSize);
    const bytes = new Uint8Array(await file.slice(start, end).arrayBuffer());
    whole.update(bytes);
    const sha = hashObject("blob", bytes);
    chunkShas.push(sha);
    if (!firstIndexBySha.has(sha)) firstIndexBySha.set(sha, i);
    const pct = Math.round(((i + 1) / totalChunks) * 100);
    toast(t("toastHashing", { name: file.name, pct }), 0);
  }
  const wholeSha = whole.digest();

  const uniqueShas = [...firstIndexBySha.keys()];
  const missingSet = new Set();
  for (let i = 0; i < uniqueShas.length; i += 500) {
    const res = await api("/v1/objects/missing", {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ shas: uniqueShas.slice(i, i + 500) }),
    });
    for (const s of res.missing) missingSet.add(s);
  }

  const queue = [...missingSet];
  let uploaded = uniqueShas.length - queue.length;
  const totalUnique = uniqueShas.length;
  const updateUploadToast = () => {
    const pct = Math.round((uploaded / totalUnique) * 100);
    toast(t("toastUploadingChunks", { name: file.name, done: uploaded, total: totalUnique, pct }), 0);
  };
  updateUploadToast();

  let cursor = 0;
  const worker = async () => {
    while (cursor < queue.length) {
      const sha = queue[cursor++];
      const idx = firstIndexBySha.get(sha);
      const start = idx * chunkSize;
      const bytes = new Uint8Array(await file.slice(start, Math.min(file.size, start + chunkSize)).arrayBuffer());
      await putObjectWithRetry(sha, "blob", bytes);
      uploaded++;
      updateUploadToast();
    }
  };
  await Promise.all(Array.from({ length: Math.min(3, queue.length) }, worker));

  toast(t("toastCommitting", { name: file.name }), 0);
  const manifestObj = { size: file.size, sha: wholeSha, chunks: chunkShas };
  if (chunkSize !== 8 * 1024 * 1024) manifestObj.chunk_size = chunkSize;
  const manifestBytes = TEXT_ENC.encode(JSON.stringify(manifestObj));
  const manifestSha = hashObject("chunks", manifestBytes);
  await putObjectWithRetry(manifestSha, "chunks", manifestBytes);

  await api("/v1/libraries/" + state.lib.id + "/fs/file", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ path: target, chunks: manifestSha }),
  });
}

async function uploadFiles(fileList) {
  if (!state.lib || !fileList?.length) return;
  const limits = state.me?.limits || state.status?.limits || {};
  const maxBytes = limits.max_file_bytes || 2 * 1024 * 1024 * 1024;
  const chunkThreshold = limits.chunk_threshold || 32 * 1024 * 1024;
  const chunkSize = limits.chunk_size || 8 * 1024 * 1024;

  for (const file of fileList) {
    if (file.size > maxBytes) {
      toast(t("toastTooLarge", { name: file.name, max: fmtBytes(maxBytes) }), 6000);
      return;
    }
    const target = state.path ? state.path + "/" + file.name : file.name;
    try {
      if (file.size > chunkThreshold) {
        await uploadChunkedFile(file, target, chunkSize);
      } else {
        toast(t("toastUploading", { name: file.name }), 0);
        await api("/v1/libraries/" + state.lib.id + "/fs/file?path=" + encodeURIComponent(target), {
          method: "PUT", body: file,
        });
      }
    } catch (err) { toast(t("toastUploadFailed", { name: file.name, err: err.message }), 6000); return; }
  }
  await refreshFiles(); await refreshMe();
  toast(t("toastUploadDone"));
}

$("btnUpload").onclick = () => $("fileInput").click();
$("fileInput").onchange = (e) => { uploadFiles(e.target.files); e.target.value = ""; };
$("btnRefresh").onclick = () => { refreshFiles(); refreshMe(); };
$("btnMkdir").onclick = async () => {
  const name = prompt(t("promptNewFolder"));
  if (!name || !name.trim()) return;
  const target = state.path ? state.path + "/" + name.trim() : name.trim();
  try {
    await api("/v1/libraries/" + state.lib.id + "/fs/mkdir", {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ path: target }),
    });
    await refreshFiles(); toast(t("toastFolderCreated"));
  } catch (err) { toast(err.message); }
};

const dz = $("dropzone");
dz.ondragover = (e) => { e.preventDefault(); if (state.lib) dz.classList.add("drag"); };
dz.ondragleave = () => dz.classList.remove("drag");
dz.ondrop = (e) => { e.preventDefault(); dz.classList.remove("drag"); uploadFiles(e.dataTransfer?.files); };

$("btnLibHistory").onclick = async () => {
  if (!state.lib) return;
  try {
    const libName = state.lib.name;
    const libId = state.lib.id;
    const data = await api("/v1/libraries/" + libId + "/log?limit=50");
    showModal(() => t("snapshotsTitle", { name: libName }), (el) => {
      if (!data.commits.length) { el.textContent = t("noCommits"); return; }
      for (const c of data.commits) {
        const row = document.createElement("div"); row.className = "hist-row";
        const info = document.createElement("div");
        const title = document.createElement("div"); title.textContent = c.message || t("noMessage");
        const sub = document.createElement("div"); sub.className = "muted"; sub.style.fontSize = "12px";
        sub.textContent = fmtTime(c.time) + " · " + c.device_name + " · #" + c.seq + " (" + c.commit.slice(0, 8) + ")";
        info.append(title, sub);
        const btn = document.createElement("button"); btn.className = "sm"; btn.textContent = t("btnRestoreSnapshot");
        btn.onclick = async () => {
          if (!confirm(t("confirmRestore", { seq: c.seq }))) return;
          try {
            await api("/v1/libraries/" + libId + "/restore", {
              method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ commit: c.commit }),
            });
            state.modalRenderer = null; $("modal").close(); await refreshFiles(); toast(t("toastRestored", { seq: c.seq }));
          } catch (err) { toast(err.message); }
        };
        row.append(info, btn); el.append(row);
      }
    });
  } catch (err) { toast(err.message); }
};

async function showFileHistory(fullPath) {
  try {
    const libId = state.lib.id;
    const data = await api("/v1/libraries/" + libId + "/history", {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ path: fullPath }),
    });
    showModal(() => t("fileHistoryTitle", { path: fullPath }), (el) => {
      if (!data.versions.length) { el.textContent = t("noVersions"); return; }
      for (const v of data.versions) {
        const row = document.createElement("div"); row.className = "hist-row";
        const info = document.createElement("div");
        info.textContent = fmtTime(v.time) + " · " + (v.sha ? fmtBytes(v.size) : t("statusDeleted")) + " · " + v.device_name;
        const btns = document.createElement("div"); btns.style.display = "flex"; btns.style.gap = "6px";
        if (v.sha) {
          const dl = document.createElement("button"); dl.className = "sm"; dl.textContent = t("btnDownloadVersion");
          dl.onclick = () => { location.href = "/v1/libraries/" + libId + "/fs/file?download=1&commit=" + v.commit + "&path=" + encodeURIComponent(fullPath); };
          btns.append(dl);
        }
        row.append(info, btns); el.append(row);
      }
    });
  } catch (err) { toast(err.message); }
}

async function loadApp() {
  await refreshMe();
  $("authView").classList.add("hidden");
  $("appView").classList.remove("hidden");
  await refreshLibs();
}

(async function init() {
  if (readSavedLang()) persistLang(state.lang);
  applyI18n();
  state.status = await api("/v1/status").catch(() => null);
  if (state.status?.bootstrap) {
    $("authHint").textContent = t("authHintBootstrap");
    setAuthMode("register");
  } else if (state.status?.signup === "closed") {
    $("authTabs").classList.add("hidden");
  }
  try {
    await loadApp();
  } catch {
    $("authView").classList.remove("hidden");
  }
})();
</script>
</body>
</html>`;

  return new Response(html, {
    status: 200,
    headers: {
      "Content-Type": "text/html; charset=utf-8",
      "Cache-Control": "no-store",
      Vary: "Accept-Language, Cookie",
      "Content-Security-Policy": `default-src 'self'; style-src 'unsafe-inline'; script-src 'nonce-${nonce}'; img-src 'self' blob: data:; frame-ancestors 'none'; base-uri 'none'`,
      "X-Frame-Options": "DENY",
      "Referrer-Policy": "no-referrer",
    },
  });
}
