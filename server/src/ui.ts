// Zero-build embedded Web Drive UI served directly by the Worker at `/`.
// Supports login/register, library management, drag-and-drop file upload,
// folder creation, inline preview, download, rename/delete, WebDAV mount info,
// snapshot / per-file version history with one-click restore, Light/Dark theme
// switching, and EN/ZH i18n.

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
<link rel="icon" type="image/png" href="/favicon.png">
<title>${pageTitle}</title>
<style>
:root{
  --bg:#F5F7FC;
  --surface:#FFFFFF;
  --surface-low:#F7F8FD;
  --surface-container:#EFF2FA;
  --surface-high:#E6E9F4;
  --text:#191B24;
  --muted:#5A5E6E;
  --outline:#727687;
  --border:#E2E6F2;
  --primary:#4DA6EC;
  --primary-h:#3895E0;
  --on-primary:#FFFFFF;
  --primary-c:#E2F2FD;
  --on-primary-c:#1B77C5;
  --secondary:#3B79B0;
  --tertiary:#A33200;
  --tertiary-c:#FFEDE6;
  --success:#0F766E;
  --success-c:#E0F4F1;
  --on-success-c:#0A4F4A;
  --danger:#BA1A1A;
  --danger-c:#FFDAD6;
  --on-danger-c:#93000A;
  --hover:#F2F5FC;
  --overlay:rgba(255,255,255,.68);
  --shadow:0 4px 20px rgba(15,23,42,.05);
  --shadow-lg:0 12px 36px rgba(15,23,42,.09);
  --ease:cubic-bezier(.2,0,0,1);
}
:root[data-theme="dark"]{
  --bg:#10131C;
  --surface:#171B26;
  --surface-low:#1C212E;
  --surface-container:#222838;
  --surface-high:#2B3245;
  --text:#E6E8F2;
  --muted:#A6AEC4;
  --outline:#8C93A8;
  --border:#2B3347;
  --primary:#67B0EB;
  --primary-h:#83C2F5;
  --on-primary:#072640;
  --primary-c:#133857;
  --on-primary-c:#D6ECFC;
  --secondary:#8EC5F0;
  --tertiary:#FFB59D;
  --tertiary-c:#4D2518;
  --success:#5EEAD4;
  --success-c:#133A37;
  --on-success-c:#CCFBF1;
  --danger:#FFB4AB;
  --danger-c:#4B1518;
  --on-danger-c:#FFDAD6;
  --hover:#1E2433;
  --overlay:rgba(23,27,38,.68);
  --shadow:0 6px 24px rgba(0,0,0,.28);
  --shadow-lg:0 16px 42px rgba(0,0,0,.44);
}
@media(prefers-color-scheme:dark){:root:not([data-theme="light"]){
  --bg:#10131C;
  --surface:#171B26;
  --surface-low:#1C212E;
  --surface-container:#222838;
  --surface-high:#2B3245;
  --text:#E6E8F2;
  --muted:#A6AEC4;
  --outline:#8C93A8;
  --border:#2B3347;
  --primary:#67B0EB;
  --primary-h:#83C2F5;
  --on-primary:#072640;
  --primary-c:#133857;
  --on-primary-c:#D6ECFC;
  --secondary:#8EC5F0;
  --tertiary:#FFB59D;
  --tertiary-c:#4D2518;
  --success:#5EEAD4;
  --success-c:#133A37;
  --on-success-c:#CCFBF1;
  --danger:#FFB4AB;
  --danger-c:#4B1518;
  --on-danger-c:#FFDAD6;
  --hover:#1E2433;
  --overlay:rgba(23,27,38,.68);
  --shadow:0 6px 24px rgba(0,0,0,.28);
  --shadow-lg:0 16px 42px rgba(0,0,0,.44);
}}
*{box-sizing:border-box}
body{
  margin:0;
  font:14px/1.55 -apple-system,BlinkMacSystemFont,"SF Pro Text","PingFang SC","Noto Sans SC","Segoe UI","Hiragino Sans GB",sans-serif;
  background:var(--bg);
  color:var(--text);
  -webkit-font-smoothing:antialiased;
  transition:background .18s var(--ease),color .18s var(--ease);
}
button,input{font:inherit;color:inherit}
svg.ico{width:15px;height:15px;flex-shrink:0;display:inline-block;vertical-align:middle}
button{
  display:inline-flex;
  align-items:center;
  justify-content:center;
  gap:6px;
  cursor:pointer;
  border:1px solid var(--border);
  background:var(--surface);
  color:var(--text);
  border-radius:9999px;
  padding:7px 15px;
  font-weight:500;
  white-space:nowrap;
  transition:background .18s var(--ease),border-color .18s var(--ease),color .18s var(--ease),box-shadow .18s var(--ease);
}
button:hover{background:var(--hover);border-color:var(--border)}
button.primary{background:var(--primary);color:var(--on-primary);border-color:transparent;font-weight:600}
button.primary:hover{background:var(--primary-h)}
button.soft{background:var(--primary-c);color:var(--on-primary-c);border-color:transparent;font-weight:600}
button.soft:hover{filter:brightness(.96)}
button.ghost{background:transparent;border-color:transparent;color:var(--muted)}
button.ghost:hover{background:var(--surface-container);color:var(--text)}
button.danger{color:var(--danger);border-color:transparent;background:transparent}
button.danger:hover{background:var(--danger-c);color:var(--on-danger-c)}
button.sm{padding:5px 12px;font-size:12.5px}
button.xs{padding:4px 10px;font-size:12px}
button.icon-btn{padding:5px;width:28px;height:28px;border-color:transparent;background:transparent;color:var(--muted)}
button.icon-btn:hover{background:var(--surface-container);color:var(--text)}
button.icon-btn.danger:hover{background:var(--danger-c);color:var(--on-danger-c)}
.theme-btn{background:var(--surface);border-color:var(--border)}
:root[data-theme="dark"] .theme-btn{background:var(--primary-c);color:var(--on-primary-c);border-color:transparent}
.lang-btn{gap:4px;font-size:12.5px;padding:5px 12px}
.lang-btn .lang-opt{color:var(--muted);font-weight:400}
.lang-btn .lang-opt.on{color:var(--primary);font-weight:700}
.lang-btn .lang-sep{color:var(--border)}
input[type=text],input[type=password]{
  width:100%;
  padding:10px 14px;
  border:1px solid var(--border);
  border-radius:12px;
  background:var(--surface-low);
  color:var(--text);
  outline:none;
  transition:border-color .18s var(--ease),background .18s var(--ease),box-shadow .18s var(--ease);
}
input[type=text]:focus,input[type=password]:focus{
  border-color:var(--primary);
  background:var(--surface);
  box-shadow:0 0 0 3px var(--primary-c);
}
.hidden{display:none!important}
.muted{color:var(--muted)}
.mono{font-family:ui-monospace,"SF Mono",Menlo,Consolas,monospace;font-variant-numeric:tabular-nums}

/* Auth view */
.auth-wrap{min-height:100vh;display:flex;align-items:center;justify-content:center;padding:24px;position:relative}
.auth-top-controls{position:fixed;top:18px;right:22px;z-index:20;display:flex;align-items:center;gap:8px}
.auth-card{
  width:100%;
  max-width:410px;
  background:var(--surface);
  border:1px solid var(--border);
  border-radius:24px;
  padding:36px 32px 32px;
  box-shadow:var(--shadow-lg);
}
.auth-brand{display:flex;flex-direction:column;align-items:center;text-align:center;margin-bottom:22px}
.brand-mark{
  width:38px;height:38px;
  display:inline-flex;align-items:center;justify-content:center;
  flex-shrink:0;
}
.brand-mark.lg{width:60px;height:60px;margin-bottom:10px}
.brand-mark img{width:100%;height:100%;display:block}
.auth-card h1{margin:0 0 6px;font-size:22px;font-weight:700;letter-spacing:-.2px}
.auth-card .muted{margin:0;font-size:13px}
.tabs{
  display:flex;gap:4px;margin:20px 0;padding:4px;
  background:var(--surface-container);
  border-radius:9999px;
}
.tabs button{
  flex:1;border-color:transparent;background:transparent;color:var(--muted);
  padding:8px 14px;font-size:13.5px;
}
.tabs button:hover{color:var(--text);background:transparent}
.tabs button.active{
  background:var(--surface);
  color:var(--primary);
  font-weight:600;
  box-shadow:0 2px 8px rgba(15,23,42,.07);
}
.field{margin-bottom:14px}
.field label{display:block;font-size:12.5px;font-weight:500;color:var(--muted);margin-bottom:6px}
.err{color:var(--danger);font-size:12.5px;min-height:20px;margin:4px 0 8px}
.auth-submit{width:100%;padding:10px 18px;font-size:14px}

/* Main workspace shell */
.app{display:grid;grid-template-rows:60px 1fr;min-height:100vh}
header{
  display:flex;align-items:center;justify-content:space-between;
  padding:0 22px;
  background:var(--surface);
  border-bottom:1px solid var(--border);
  gap:12px;
  position:sticky;top:0;z-index:15;
}
.brand{font-weight:700;font-size:17px;letter-spacing:-.2px;display:flex;align-items:center;gap:10px}
.badge{
  font-size:11.5px;padding:3px 10px;border-radius:9999px;
  background:var(--primary-c);color:var(--on-primary-c);
  font-weight:600;letter-spacing:.1px;
}
.header-right{display:flex;align-items:center;gap:8px;flex-wrap:wrap}
.quota-pill{
  display:inline-flex;align-items:center;gap:9px;
  padding:5px 13px;border-radius:9999px;
  background:var(--surface-low);border:1px solid var(--border);
  font-size:12px;color:var(--muted);cursor:pointer;
}
.quota-pill:hover{background:var(--surface-container);border-color:var(--primary)}
.bar{display:flex;width:76px;height:6px;background:var(--surface-high);border-radius:9999px;overflow:hidden}
.bar>i{display:block;height:100%;background:var(--primary);width:0%;transition:width .25s var(--ease)}
.bar>i.hist{background:#f59e0b}
.storage-bar{display:flex;width:100%;height:10px;background:var(--surface-high);border-radius:9999px;overflow:hidden;margin:8px 0 12px}
.storage-bar>i{display:block;height:100%;background:var(--primary);width:0%;transition:width .25s var(--ease)}
.storage-bar>i.hist{background:#f59e0b}
.storage-grid{display:grid;grid-template-columns:repeat(3,1fr);gap:8px;margin-bottom:14px}
.storage-stat{padding:10px 12px;border-radius:12px;background:var(--surface-low);border:1px solid var(--border)}
.storage-stat .k{font-size:11.5px;color:var(--muted);display:flex;align-items:center;gap:6px;margin-bottom:4px}
.storage-stat .v{font-size:14px;font-weight:600;color:var(--text)}
.dot{display:inline-block;width:8px;height:8px;border-radius:9999px}
.dot.cur{background:var(--primary)}
.dot.hist{background:#f59e0b}
.storage-actions{display:flex;flex-wrap:wrap;gap:8px;margin-top:12px}
.user-pill{
  display:inline-flex;align-items:center;gap:7px;
  padding:4px 12px 4px 5px;border-radius:9999px;
  background:var(--surface-low);border:1px solid var(--border);
  font-size:12.5px;font-weight:500;color:var(--text);
}
.avatar{
  width:22px;height:22px;border-radius:9999px;
  background:var(--primary-c);color:var(--on-primary-c);
  display:inline-flex;align-items:center;justify-content:center;
  font-size:11.5px;font-weight:700;text-transform:uppercase;
}

.main{display:grid;grid-template-columns:248px 1fr;min-height:0}
@media(max-width:860px){.main{grid-template-columns:1fr}}

/* Left Sidebar */
aside{
  background:var(--bg);
  padding:18px 14px;
  display:flex;flex-direction:column;gap:12px;
}
.side-head{display:flex;align-items:center;justify-content:space-between;padding:0 6px}
.side-head strong{font-size:13px;font-weight:600;color:var(--muted);letter-spacing:.2px}
.lib-list{display:flex;flex-direction:column;gap:4px}
.lib-item{
  display:flex;align-items:center;justify-content:space-between;
  padding:9px 10px 9px 12px;
  border-radius:12px;cursor:pointer;gap:6px;
  color:var(--text);
  transition:background .16s var(--ease),color .16s var(--ease);
}
.lib-item:hover{background:var(--surface-container)}
.lib-item.active{background:var(--primary-c);color:var(--on-primary-c);font-weight:600}
.lib-name{display:flex;align-items:center;gap:9px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;flex:1;font-size:13.5px}
.lib-name span{overflow:hidden;text-overflow:ellipsis}
.lib-ops{display:inline-flex;align-items:center;gap:2px;opacity:.65;transition:opacity .15s}
.lib-item:hover .lib-ops,.lib-item.active .lib-ops{opacity:1}

/* Workspace Card */
.content{padding:16px 22px 20px 8px;display:flex;flex-direction:column;min-width:0}
@media(max-width:860px){.content{padding:12px 14px 20px}}
.workspace-card{
  position:relative;
  background:var(--surface);
  border:1px solid var(--border);
  border-radius:20px;
  box-shadow:var(--shadow);
  display:flex;flex-direction:column;
  flex:1;min-height:0;overflow:hidden;
}
.workspace-card.is-loading > :not(.workspace-overlay){pointer-events:none;user-select:none}
.workspace-overlay{
  position:absolute;inset:0;z-index:20;
  display:flex;align-items:center;justify-content:center;
  background:var(--overlay);
  backdrop-filter:blur(2px);
  -webkit-backdrop-filter:blur(2px);
  opacity:0;pointer-events:none;
  transition:opacity .15s var(--ease);
}
.workspace-overlay.is-visible{opacity:1;pointer-events:auto}
.workspace-overlay-inner{
  display:inline-flex;align-items:center;gap:10px;
  padding:10px 18px;border-radius:9999px;
  background:var(--surface);border:1px solid var(--border);
  box-shadow:var(--shadow-lg);
  color:var(--text);font-size:13.5px;font-weight:500;
}
.workspace-overlay .spinner{width:16px;height:16px}
.toolbar{
  display:flex;align-items:center;justify-content:space-between;
  gap:12px;flex-wrap:wrap;
  padding:16px 20px;
  border-bottom:1px solid var(--border);
}
.crumbs-wrap{display:flex;align-items:center;gap:10px;min-width:0}
.crumb-ico{
  width:32px;height:32px;border-radius:10px;
  background:var(--primary-c);color:var(--primary);
  display:inline-flex;align-items:center;justify-content:center;flex-shrink:0;
}
.crumbs{display:flex;align-items:center;gap:5px;flex-wrap:wrap;font-size:15px;font-weight:600}
.crumbs a{color:var(--text);text-decoration:none;cursor:pointer;padding:2px 6px;border-radius:8px;transition:background .15s,color .15s}
.crumbs a:hover{background:var(--surface-container);color:var(--primary)}
.crumbs .sep{color:var(--outline);font-weight:400}
.actions{display:flex;gap:8px;flex-wrap:wrap;align-items:center}
.search-box{position:relative;display:flex;align-items:center;gap:6px}
.search-ico{position:absolute;left:12px;color:var(--muted);pointer-events:none}
.search-input{
  width:210px;
  padding:6px 14px 6px 33px;
  border:1px solid var(--border);
  border-radius:9999px;
  background:var(--surface-low);
  color:var(--text);
  font-size:12.5px;
  outline:none;
  transition:border-color .18s var(--ease),background .18s var(--ease),width .18s var(--ease);
}
.search-input:focus{border-color:var(--primary);background:var(--surface);box-shadow:0 0 0 3px var(--primary-c)}
.search-banner{
  display:flex;align-items:center;justify-content:space-between;gap:10px;
  margin:12px 20px 0;padding:9px 14px;border-radius:12px;
  background:var(--primary-c);color:var(--on-primary-c);font-size:12.5px;font-weight:500;
}
.sub-path{font-size:11.5px;color:var(--muted);margin-left:8px;font-weight:400}

.dropzone{
  display:flex;flex-direction:column;flex:1;min-height:260px;
  transition:background .18s var(--ease);
}
.dropzone.drag{background:var(--primary-c);outline:2px dashed var(--primary);outline-offset:-6px;border-radius:14px}
.table-wrap{flex:1;overflow:auto}
table{width:100%;border-collapse:collapse}
th,td{padding:11px 18px;text-align:left;border-bottom:1px solid var(--border)}
th{
  font-size:12px;color:var(--muted);font-weight:600;
  background:var(--surface-low);
  position:sticky;top:0;z-index:2;
}
tbody tr{transition:background .14s var(--ease)}
tbody tr:hover td{background:var(--hover)}
tbody tr.dragging{opacity:.45}
tbody tr.drop-target td{background:var(--primary-c)!important;box-shadow:inset 0 2px 0 var(--primary),inset 0 -2px 0 var(--primary)}
.crumbs a.drop-target{background:var(--primary-c)!important;color:var(--on-primary-c)!important;outline:2px solid var(--primary);outline-offset:-1px}
.move-select{width:100%;padding:9px 12px;border:1px solid var(--border);border-radius:10px;background:var(--surface-low);color:var(--text);font:inherit;outline:none}
.move-select:focus{border-color:var(--primary);box-shadow:0 0 0 3px var(--primary-c)}
.move-crumbs{display:flex;align-items:center;gap:4px;flex-wrap:wrap;padding:8px 10px;border-radius:10px;background:var(--surface-container);font-size:13px;font-weight:600;margin:10px 0 8px}
.move-crumbs a{cursor:pointer;padding:2px 6px;border-radius:6px;color:var(--text)}
.move-crumbs a:hover{background:var(--surface);color:var(--primary)}
.move-list{max-height:240px;overflow:auto;border:1px solid var(--border);border-radius:12px;background:var(--surface-low)}
.move-row{display:flex;align-items:center;justify-content:space-between;gap:8px;padding:9px 12px;border-bottom:1px solid var(--border);cursor:pointer;font-size:13.5px}
.move-row:last-child{border-bottom:none}
.move-row:hover{background:var(--hover)}
.move-row.disabled{opacity:.45;cursor:not-allowed}
.move-row.disabled:hover{background:transparent}
.move-foot{display:flex;align-items:center;justify-content:space-between;gap:10px;margin-top:14px;flex-wrap:wrap}
tbody tr:last-child td{border-bottom:none}
.name-cell{display:flex;align-items:center;gap:12px;cursor:pointer;font-weight:500}
.name-cell:hover .item-label{color:var(--primary)}
.file-chip{
  width:32px;height:32px;border-radius:10px;flex-shrink:0;
  display:inline-flex;align-items:center;justify-content:center;
}
.file-chip.dir{background:var(--primary-c);color:var(--primary)}
.file-chip.pdf{background:var(--danger-c);color:var(--danger)}
.file-chip.img{background:var(--primary-c);color:var(--primary)}
.file-chip.arc{background:var(--tertiary-c);color:var(--tertiary)}
.file-chip.doc{background:var(--surface-container);color:var(--secondary)}
.file-chip.bin{background:var(--surface-container);color:var(--muted)}
.meta-cell{font-size:12.5px;color:var(--muted);white-space:nowrap}
.row-actions{display:flex;gap:4px;justify-content:flex-end;white-space:nowrap}
.row-actions button.dl-btn{color:var(--primary);border-color:transparent;background:transparent}
.row-actions button.dl-btn:hover{background:var(--primary-c);color:var(--on-primary-c)}
.empty{padding:54px 20px;text-align:center;color:var(--muted);font-size:13.5px}
.loading-inline{display:inline-flex;align-items:center;gap:8px}
.spinner{
  width:14px;height:14px;border-radius:9999px;
  border:2px solid var(--border);border-top-color:var(--primary);
  display:inline-block;animation:cc-spin .7s linear infinite;flex-shrink:0;
}
tbody.is-loading{pointer-events:none}
@keyframes cc-spin{to{transform:rotate(360deg)}}
.drop-footer{
  margin:10px 18px 14px;
  padding:10px 14px;
  border:1.5px dashed var(--border);
  border-radius:14px;
  background:var(--surface-low);
  color:var(--muted);
  font-size:12.5px;
  display:flex;align-items:center;justify-content:center;gap:8px;
  transition:border-color .18s var(--ease),background .18s var(--ease),color .18s var(--ease);
}
.dropzone.drag .drop-footer{border-color:var(--primary);background:var(--primary-c);color:var(--on-primary-c)}

/* Toast & Modal */
.toast{
  position:fixed;right:22px;bottom:22px;
  background:var(--text);color:var(--surface);
  padding:10px 18px;border-radius:9999px;
  box-shadow:var(--shadow-lg);font-size:13px;font-weight:500;
  z-index:50;max-width:400px;
}
dialog{
  border:1px solid var(--border);
  border-radius:20px;
  background:var(--surface);
  color:var(--text);
  padding:24px;
  width:min(680px,92vw);
  max-height:84vh;
  overflow:auto;
  box-shadow:var(--shadow-lg);
}
dialog::backdrop{background:rgba(16,19,28,.48);backdrop-filter:blur(4px)}
.dlg-head{display:flex;align-items:center;justify-content:space-between;margin-bottom:14px;gap:12px}
.dlg-head h3{margin:0;font-size:16.5px;font-weight:700}
pre.preview{
  white-space:pre-wrap;word-break:break-word;
  background:var(--surface-low);border:1px solid var(--border);
  padding:14px 16px;border-radius:14px;max-height:60vh;overflow:auto;
  font:13px/1.55 ui-monospace,"SF Mono",Menlo,monospace;
}
img.preview{max-width:100%;max-height:60vh;border-radius:14px;display:block;margin:0 auto}
code.box{
  display:block;padding:11px 14px;
  background:var(--surface-low);border:1px solid var(--border);
  border-radius:12px;word-break:break-all;
  font:12.5px ui-monospace,"SF Mono",Menlo,monospace;margin:10px 0;
}
.hist-row{
  display:flex;align-items:center;justify-content:space-between;
  padding:11px 0;border-bottom:1px solid var(--border);gap:12px;
}
.hist-row:last-child{border-bottom:none}
.badge-btn{
  display:inline-flex;align-items:center;gap:4px;
  border:1px solid color-mix(in srgb,var(--primary) 35%,transparent);
  font-size:11.5px;padding:3px 10px;border-radius:9999px;
  background:var(--primary-c);color:var(--on-primary-c);
  font-weight:600;letter-spacing:.1px;cursor:pointer;
  transition:filter .16s var(--ease),border-color .16s var(--ease);
}
.badge-btn:hover{filter:brightness(.95);border-color:var(--primary)}
.badge-btn svg.ico{width:12px;height:12px}
.bk-card{
  padding:12px 14px;border-radius:12px;border:1px solid var(--border);
  background:var(--surface-low);margin-bottom:8px;
  display:flex;align-items:center;justify-content:space-between;gap:12px;flex-wrap:wrap;
}
.bk-card.active{border-color:var(--primary);background:var(--primary-c)}
.bk-meta{font-size:12px;color:var(--muted);margin-top:2px}
.bk-actions{display:flex;gap:6px;flex-wrap:wrap;align-items:center}
.bk-section{margin-top:16px;padding-top:14px;border-top:1px solid var(--border)}
.bk-section h4{margin:0 0 8px;font-size:13.5px;font-weight:600}
.bk-form{display:grid;grid-template-columns:1fr 1fr;gap:8px}
.bk-form .full{grid-column:1 / -1}
.bk-form label{display:block;font-size:11.5px;color:var(--muted);margin-bottom:3px}
.bk-check{display:flex;align-items:center;gap:6px;font-size:12.5px;color:var(--text)}
.bk-check input{width:auto}
.job-box{
  padding:10px 12px;border-radius:12px;border:1px solid var(--border);
  background:var(--surface-container);font-size:12.5px;margin-top:8px;
}
.share-controls{display:flex;gap:8px;flex-wrap:wrap;align-items:center;margin:8px 0}
.share-controls select{width:auto;min-width:108px;padding:5px 8px;font-size:12.5px}
.share-note{font-size:12px;color:var(--muted);background:var(--surface-low);border:1px solid var(--border);border-radius:10px;padding:9px 12px;margin:8px 0}
.share-warn{font-size:12.5px;color:#b45309;background:color-mix(in srgb,#f59e0b 12%,transparent);border:1px solid color-mix(in srgb,#f59e0b 35%,transparent);border-radius:10px;padding:10px 12px;margin:8px 0}
pre.picgo-box{
  white-space:pre-wrap;word-break:break-all;
  background:var(--surface-low);border:1px solid var(--border);
  padding:10px 12px;border-radius:10px;font:12px/1.5 ui-monospace,"SF Mono",Menlo,monospace;margin:8px 0;
}
@media(max-width:600px){.bk-form{grid-template-columns:1fr}}
@media(prefers-reduced-motion:reduce){*{transition:none!important}}
</style>
</head>
<body>
<div id="authView" class="auth-wrap hidden">
  <div class="auth-top-controls">
    <button class="sm theme-btn" id="btnThemeAuth" type="button"></button>
    <button class="sm lang-btn" id="btnLangAuth" type="button"></button>
  </div>
  <div class="auth-card">
    <div class="auth-brand">
      <div class="brand-mark lg" aria-hidden="true">
        <img src="/favicon.png" alt="">
      </div>
      <h1>CloudCove</h1>
      <p class="muted" id="authHint"></p>
    </div>
    <div class="tabs" id="authTabs">
      <button id="tabLogin" class="active" type="button" data-i18n="tabLogin"></button>
      <button id="tabReg" type="button" data-i18n="tabReg"></button>
    </div>
    <form id="authForm">
      <div class="field"><label data-i18n="labelUsername"></label><input id="uName" type="text" autocomplete="username" required></div>
      <div class="field"><label data-i18n="labelPassword"></label><input id="uPass" type="password" autocomplete="current-password" required></div>
      <div class="field hidden" id="displayField"><label data-i18n="labelDisplayName"></label><input id="uDisp" type="text"></div>
      <div class="err" id="authErr"></div>
      <button class="primary auth-submit" type="submit" id="authSubmit"></button>
    </form>
  </div>
</div>

<div id="appView" class="app hidden">
  <header>
    <div class="brand">
      <span class="brand-mark" aria-hidden="true">
        <img src="/favicon.png" alt="">
      </span>
      <span>CloudCove</span>
      <span class="badge" id="storageBadge">R2</span>
    </div>
    <div class="header-right">
      <button class="quota-pill" id="btnStorage" type="button">
        <svg class="ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M17.5 19H9a7 7 0 1 1 6.71-9h1.79a4.5 4.5 0 1 1 0 9Z"/></svg>
        <span id="quotaText" class="mono">0 B</span>
        <span class="bar"><i id="quotaBar"></i><i id="quotaHistBar" class="hist"></i></span>
      </button>
      <button class="sm" id="btnShares" type="button">
        <svg class="ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71"/><path d="M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"/></svg>
        <span data-i18n="btnShares"></span>
      </button>
      <button class="sm" id="btnSettings" type="button">
        <svg class="ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h.01a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1z"/></svg>
        <span data-i18n="btnSettings"></span>
      </button>
      <button class="sm theme-btn" id="btnThemeApp" type="button"></button>
      <button class="sm lang-btn" id="btnLangApp" type="button"></button>
      <span class="user-pill">
        <span class="avatar" id="userAvatar">U</span>
        <span id="userLabel"></span>
      </span>
      <button class="sm ghost" id="btnLogout" type="button" data-i18n="btnLogout"></button>
    </div>
  </header>
  <div class="main">
    <aside>
      <div class="side-head">
        <strong data-i18n="sideLibraries"></strong>
        <button class="xs soft" id="btnNewLib" type="button" data-i18n="btnNewLib"></button>
      </div>
      <div id="libList" class="lib-list"></div>
    </aside>
    <section class="content">
      <div class="workspace-card" id="workspaceCard">
        <div class="workspace-overlay" id="workspaceOverlay" role="status" aria-live="polite" aria-hidden="true">
          <div class="workspace-overlay-inner">
            <span class="spinner" aria-hidden="true"></span>
            <span data-i18n="loadingFiles"></span>
          </div>
        </div>
        <div class="toolbar">
          <div class="crumbs-wrap">
            <span class="crumb-ico" aria-hidden="true">
              <svg class="ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/></svg>
            </span>
            <div class="crumbs" id="crumbs"></div>
          </div>
          <div class="actions" id="fileActions">
            <div class="search-box">
              <svg class="ico search-ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><circle cx="11" cy="11" r="7"/><path d="m20 20-3.5-3.5"/></svg>
              <input type="search" id="searchInput" class="search-input">
              <button class="sm hidden" id="btnSearch" type="button" data-i18n="btnSearch"></button>
              <button class="sm hidden" id="btnClearSearch" type="button" data-i18n="btnClearSearch"></button>
            </div>
            <input type="file" id="fileInput" multiple class="hidden">
            <button class="sm" id="btnMkdir" type="button">
              <svg class="ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 10v6m-3-3h6M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/></svg>
              <span data-i18n="btnMkdir"></span>
            </button>
            <button class="sm" id="btnLibHistory" type="button">
              <svg class="ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M3 12a9 9 0 1 0 3-6.7L3 8m0-5v5h5m4 0v5l3 2"/></svg>
              <span data-i18n="btnLibHistory"></span>
            </button>
            <button class="sm" id="btnRefresh" type="button">
              <svg class="ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M21 12a9 9 0 0 0-15.5-6.3L3 8m0-5v5h5M3 12a9 9 0 0 0 15.5 6.3L21 16m0 5v-5h-5"/></svg>
              <span data-i18n="btnRefresh"></span>
            </button>
            <button class="primary sm" id="btnUpload" type="button">
              <svg class="ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 16V4m0 0-4 4m4-4 4 4M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/></svg>
              <span data-i18n="btnUpload"></span>
            </button>
          </div>
        </div>
        <div id="searchBanner" class="search-banner hidden">
          <span id="searchSummary"></span>
          <button class="xs" id="btnBannerClear" type="button" data-i18n="btnClearSearch"></button>
        </div>
        <div class="dropzone" id="dropzone">
          <div class="table-wrap">
            <table>
              <thead><tr><th data-i18n="thName"></th><th style="width:116px" data-i18n="thSize"></th><th style="width:196px" data-i18n="thMtime"></th><th style="width:284px;text-align:right" data-i18n="thActions"></th></tr></thead>
              <tbody id="fileBody"></tbody>
            </table>
          </div>
          <div class="drop-footer" id="dropHint">
            <svg class="ico" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M12 16V8m0 0-3 3m3-3 3 3M20 16.5A4.5 4.5 0 0 0 17.5 8h-1.2A7 7 0 1 0 5 16.3"/></svg>
            <span data-i18n="dropHint"></span>
          </div>
        </div>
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
const THEME_KEY = "cloudcove_theme";
const SERVER_LANG = "${initialLang}";

const I18N = {
  en: {
    pageTitle: "CloudCove Drive",
    htmlLang: "en",
    locale: "en-US",
    switchLangTitle: "Switch to 简体中文",
    themeLight: "Light",
    themeDark: "Dark",
    switchThemeToDark: "Switch to dark mode",
    switchThemeToLight: "Switch to light mode",
    authHint: "Private cloud drive powered by Cloudflare R2 / DO / D1",
    authHintBootstrap: "First launch: public registration will close automatically after creating your account",
    tabLogin: "Sign in",
    tabReg: "Register",
    labelUsername: "Username",
    labelPassword: "Password (at least 6 chars)",
    labelDisplayName: "Display name (optional)",
    btnSignIn: "Sign in",
    btnCreateAccount: "Create account",
    btnSettings: "Settings",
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
    dropHint: "Drag & drop files here to upload to current folder",
    modalClose: "Close",
    requestFailed: "Request failed ({status})",
    davTitle: "WebDAV Connection",
    davDesc: "Enter the URL below in macOS Finder (Go → Connect to Server), Windows Explorer, or rclone, and sign in with your username and password:",
    davCopyAll: "Copy all-libraries URL",
    davCopiedAll: "WebDAV URL copied",
    davSingleDesc: "Mount current library only ({name}):",
    davCopySingle: "Copy current library URL",
    davCopiedSingle: "Library WebDAV URL copied",
    davFolderDesc: "Mount current folder only ({name}):",
    davCopyFolder: "Copy current folder URL",
    davCopiedFolder: "Folder WebDAV URL copied",
    settingsTitle: "Settings",
    pwdTitle: "Change Password",
    pwdHint: "After changing your password, WebDAV clients must use the new one.",
    pwdOld: "Current password",
    pwdNew: "New password (6–128 chars)",
    pwdConfirm: "Confirm new password",
    pwdSubmit: "Update password",
    pwdSaving: "Saving...",
    pwdEmpty: "Please fill in all password fields",
    pwdLen: "New password must be 6–128 characters",
    pwdMismatch: "New passwords do not match",
    pwdChanged: "Password updated. WebDAV clients must use the new password.",
    noLibs: "No libraries yet — click + New above",
    btnRenameShort: "Rename",
    btnDeleteShort: "Delete",
    promptRenameLib: "Enter new library name",
    toastRenamed: "Renamed",
    confirmDeleteLib: 'Delete library "{name}"?',
    toastDeletedLib: "Library deleted",
    promptNewLib: "New library name (e.g. Work Docs, Photos)",
    toastLibCreated: "Library created",
    emptyFolder: "Empty folder — click Upload or drag files here",
    loadingFiles: "Loading...",
    btnDownload: "Download",
    btnHistory: "History",
    btnRename: "Rename",
    btnMove: "Move",
    moveTitle: 'Move "{name}"',
    moveTargetLib: "Target library",
    moveEmptyDirs: "No subfolders here",
    moveHere: "Move Here",
    moveLoading: "Loading folders...",
    moveSameDir: "Already in this folder",
    moveInvalidSelf: "Cannot move a folder into itself",
    toastMoved: 'Moved "{name}" to {dst}',
    toastMovedCrossLib: 'Moved "{name}" to {lib} / {dst}',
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
    quotaTooltip: "Current files: {cur} · History & reclaimable: {hist} / {quota} (click to manage storage)",
    storageTitle: "Storage Management",
    storageCurrent: "Current Files",
    storageHistory: "History & Reclaimable",
    storageTotal: "Total Used",
    storageDesc: "CloudCove keeps deleted/overwritten files in snapshot history so you can restore them. You can reclaim unreferenced chunks immediately, or clear old history snapshots to free space now.",
    btnReclaimNow: "Reclaim Space Now",
    btnClearAllHistory: "Clear All History & Reclaim",
    confirmClearAllHistory: "Clear all historical snapshots across every library and empty deleted-library trash? Your current files will NOT be affected, and freed space cannot be restored.",
    toastReclaimed: "Storage cleanup done: freed {freed}",
    btnClearLibHistory: "Clear History",
    confirmClearLibHistory: 'Clear all older snapshots of "{name}"? Current files stay untouched.',
    toastLibHistoryCleared: "Cleared {commits} old snapshot(s), freed {freed}",
    storageByLib: "Clear history by library",
    storageLoading: "Calculating per-library history...",
    storageLibHistory: "History {bytes} · {commits} old snapshot(s)",
    storageNoHistory: "No old snapshots",
    storageReclaimableNote: 'Additional {bytes} of unreferenced space (deleted libraries or orphan chunks) can be freed via "Reclaim Space Now".',
    bkTitle: "Storage Backends & Migration",
    bkDesc: "Switching takes effect immediately: reads and writes go straight to the new backend without auto-migrating. Old data stays untouched unless you manually delete it.",
    bkActive: "Active",
    bkUnavailable: "Not bound",
    bkSwitch: "Switch Here",
    bkMigrateToActive: "Migrate to Active",
    bkDeleteOld: "Delete Old Data",
    bkIncludeUnmigrated: "Also delete unmigrated originals (permanent data loss!)",
    bkStatsLine: "Primary: {pCount} ({pBytes}) · Migrated copies: {cCount} ({cBytes})",
    bkConfirmSwitch: 'Switch active backend to "{name}" immediately? Existing files on the old backend will NOT be migrated automatically.',
    bkConfirmMigrate: 'Copy all unmigrated blobs from "{name}" to the active backend? Source data will be kept.',
    bkConfirmPurgeCopies: 'Delete migrated copies left on "{name}"? Active backend files will NOT be affected.',
    bkConfirmPurgeAll: 'WARNING: Permanently delete ALL objects on "{name}", including unmigrated originals? This CANNOT be undone.',
    bkSwitched: 'Switched active backend to "{name}"',
    bkJobTitle: "Background Jobs",
    bkJobMigrate: "Migrate",
    bkJobPurge: "Purge",
    bkJobCancel: "Cancel",
    bkJobCancelled: "Cancelled",
    bkJobStatusRunning: "Running",
    bkJobStatusDone: "Completed",
    bkJobStatusFailed: "Failed",
    bkJobStatusCancelled: "Cancelled",
    bkJobProgress: "{done} object(s) · {bytes} · Skipped {skipped} · Users {uDone}/{uTotal}",
    bkJobStarted: "Background job started",
    bkAddS3Title: "Add / Update S3 Profile",
    bkName: "Display Name",
    bkEndpoint: "Endpoint URL",
    bkBucket: "Bucket",
    bkPrefix: "Prefix (required)",
    bkPrefixRequired: "S3 prefix is required (e.g. cloudcove/)",
    bkRegion: "Region",
    bkAk: "Access Key ID",
    bkSk: "Secret Access Key (leave blank when updating to keep existing)",
    bkPathStyle: "Force path-style URL (recommended for MinIO / B2 / OCI)",
    bkTest: "Test Connection",
    bkSave: "Save Profile",
    bkDeleteProfile: "Remove",
    bkConfirmDeleteProfile: 'Remove S3 profile "{name}"? Bucket contents are untouched.',
    bkTestOk: "Connection OK ({ms} ms)",
    bkSaved: "S3 profile saved",
    bkNoR2Hint: "Tip: To switch back to R2, deploy this Worker with the R2 OBJECTS binding enabled.",
    btnShares: "Shares",
    btnShare: "Share",
    shModalTitle: "Share Link · {name}",
    shHubTitle: "Shares & Image Host",
    shTabLinks: "Share Links",
    shTabImages: "Image Host & API",
    shDisabledWarn: "Share links and image hosting are only enabled on R2 or external S3 storage (disabled on DO Blobs).",
    shExpiryLabel: "Expiration",
    shExp1h: "1 hour",
    shExp1d: "1 day",
    shExp7d: "7 days",
    shExp30d: "30 days",
    shExpPerm: "Permanent",
    shForceDownload: "Force attachment download",
    shCreateLink: "Create Link",
    shLinkCreated: "Share link created",
    shRevoke: "Revoke",
    shRevoked: "Revoked",
    shConfirmRevoke: "Revoke this share link? Existing embeds will stop working.",
    shCopyUrl: "Copy URL",
    shCopyToken: "Copy Token",
    shCopyMd: "Copy Markdown",
    shCopyHtml: "Copy HTML",
    shCopyPicgo: "Copy PicGo Config",
    shCopied: "Copied",
    shNoLinks: "No active share links yet.",
    shPermanent: "Permanent",
    shExpired: "Expired",
    shExpiresAt: "Expires {time}",
    shWidth: "Scale",
    shOrig: "Original",
    shQuality: "Quality",
    shNoImagesBinding: "Server has no Cloudflare IMAGES binding; variant parameters will serve the original image (fallback mode).",
    shImagesBindingOn: "On-demand resizing enabled via Cloudflare IMAGES binding (scale: 25%/50%/75%/200%, quality: 75/90).",
    shUploadTitle: "Quick Image Upload",
    shUploadBtn: "Upload Image",
    shUploading: "Uploading...",
    shUploadDone: "Image uploaded",
    shTargetLib: "Target Library",
    shPrefix: "Folder prefix (optional)",
    shTokensTitle: "Upload Tokens (PicGo / API)",
    shTokenName: "Token name",
    shCreateToken: "Create Token",
    shTokenOnceWarn: "Copy this token now — it will not be shown again.",
    shTokenRevoked: "Token revoked",
    shNoTokens: "No upload tokens yet.",
    shPicgoTitle: "PicGo Custom Web Uploader",
    shNoLibs: "Create a library first before uploading images.",
    shPickImageFirst: "Please choose an image file first.",
    shLastUsed: "Last used {time}",
    shNeverUsed: "Never used",
    shConfirmRevokeToken: 'Revoke upload token "{name}"?',
    shPasteHint: "Tip: you can also paste an image with Ctrl/Cmd+V while this tab is open.",
  },
  zh: {
    pageTitle: "CloudCove 网盘",
    htmlLang: "zh-CN",
    locale: "zh-CN",
    switchLangTitle: "Switch to English",
    themeLight: "浅色",
    themeDark: "深色",
    switchThemeToDark: "切换到深色模式",
    switchThemeToLight: "切换到浅色模式",
    authHint: "基于 Cloudflare R2 / DO / D1 的私有云盘",
    authHintBootstrap: "首次启动：创建你的个人账号后将自动关闭公开注册",
    tabLogin: "登录",
    tabReg: "注册",
    labelUsername: "用户名",
    labelPassword: "密码（至少 6 位）",
    labelDisplayName: "显示名称（可选）",
    btnSignIn: "登录",
    btnCreateAccount: "创建账号",
    btnSettings: "设置",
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
    dropHint: "拖拽文件到此处即可上传至当前目录",
    modalClose: "关闭",
    requestFailed: "请求失败 ({status})",
    davTitle: "WebDAV 挂载信息",
    davDesc: "在 macOS Finder（前往 → 连接服务器）、Windows 资源管理器或 rclone 中填入下方地址，使用当前账号的用户名与密码登录：",
    davCopyAll: "复制全部资料库地址",
    davCopiedAll: "已复制 WebDAV 地址",
    davSingleDesc: "仅挂载当前资料库（{name}）：",
    davCopySingle: "复制当前资料库地址",
    davCopiedSingle: "已复制当前资料库地址",
    davFolderDesc: "仅挂载当前文件夹（{name}）：",
    davCopyFolder: "复制当前文件夹地址",
    davCopiedFolder: "已复制当前文件夹地址",
    settingsTitle: "设置",
    pwdTitle: "修改密码",
    pwdHint: "修改后，WebDAV 客户端需使用新密码登录。",
    pwdOld: "原密码",
    pwdNew: "新密码（6-128 个字符）",
    pwdConfirm: "确认新密码",
    pwdSubmit: "确认修改",
    pwdSaving: "保存中...",
    pwdEmpty: "请填写所有密码项",
    pwdLen: "新密码长度需在 6-128 个字符之间",
    pwdMismatch: "两次输入的新密码不一致",
    pwdChanged: "密码已修改，WebDAV 客户端需使用新密码",
    noLibs: "暂无资料库，点击右上角新建",
    btnRenameShort: "重命名",
    btnDeleteShort: "删除",
    promptRenameLib: "输入新的资料库名称",
    toastRenamed: "已重命名",
    confirmDeleteLib: "确定删除资料库「{name}」吗？",
    toastDeletedLib: "已删除资料库",
    promptNewLib: "新建资料库名称（例如：工作文档、照片备份）",
    toastLibCreated: "资料库已创建",
    emptyFolder: "空文件夹 —— 点击「上传文件」或直接将文件拖拽到此区域",
    loadingFiles: "正在加载...",
    btnDownload: "下载",
    btnHistory: "历史",
    btnRename: "重命名",
    btnMove: "移动",
    moveTitle: "移动「{name}」",
    moveTargetLib: "目标资料库",
    moveEmptyDirs: "此目录下暂无子文件夹",
    moveHere: "移动到此处",
    moveLoading: "正在加载目录...",
    moveSameDir: "已在当前目录中",
    moveInvalidSelf: "不能移动到自身或子目录",
    toastMoved: "已移动「{name}」至 {dst}",
    toastMovedCrossLib: "已移动「{name}」至 {lib} / {dst}",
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
    quotaTooltip: "当前文件 {cur} · 历史与待回收 {hist} / 总配额 {quota}（点击管理空间）",
    storageTitle: "存储空间管理",
    storageCurrent: "当前文件",
    storageHistory: "历史与待回收",
    storageTotal: "已用总计",
    storageDesc: "为防止误删，CloudCove 默认保留文件的历史快照版本。你可以立即回收无引用残留数据，或清理旧历史快照以立即释放云端空间。",
    btnReclaimNow: "立即回收空间",
    btnClearAllHistory: "清理全部历史版本并回收",
    confirmClearAllHistory: "确定清理所有资料库的旧历史快照并清空回收站吗？当前最新文件不受影响，但已清理的历史版本将无法恢复。",
    toastReclaimed: "空间清理完成：已释放 {freed}",
    btnClearLibHistory: "清理历史版本",
    confirmClearLibHistory: "确定清理资料库「{name}」的所有旧快照历史吗？当前最新文件保持不变。",
    toastLibHistoryCleared: "已清理 {commits} 条旧快照，释放 {freed}",
    storageByLib: "按资料库清理历史版本",
    storageLoading: "正在统计各资料库历史占用...",
    storageLibHistory: "历史占用 {bytes} · {commits} 条旧快照",
    storageNoHistory: "无历史版本",
    storageReclaimableNote: "另有 {bytes} 无引用待回收空间（来自已删除资料库或中断上传残留），可点击「立即回收空间」释放。",
    bkTitle: "存储后端与迁移管理",
    bkDesc: "切换立即生效：读写直接走新后端，不会自动迁移。旧后端数据会一直保留，除非你手动触发删除。",
    bkActive: "当前使用",
    bkUnavailable: "未绑定",
    bkSwitch: "切换到此",
    bkMigrateToActive: "迁移到当前后端",
    bkDeleteOld: "清理旧数据",
    bkIncludeUnmigrated: "同时删除未迁移原件（永久丢失，不可恢复！）",
    bkStatsLine: "主份：{pCount} 个（{pBytes}）· 已迁移副本：{cCount} 个（{cBytes}）",
    bkConfirmSwitch: "确定立即切换到「{name}」吗？旧后端已有文件不会自动迁移。",
    bkConfirmMigrate: "确定手动把「{name}」的未迁移大文件复制到当前后端吗？源数据会继续保留。",
    bkConfirmPurgeCopies: "确定删除留在「{name}」上的已迁移副本吗？当前后端文件不受影响。",
    bkConfirmPurgeAll: "警告：确定永久清空「{name}」上的全部对象（包含尚未迁移的原件）吗？此操作无法撤销！",
    bkSwitched: "已切换至「{name}」",
    bkJobTitle: "后台任务",
    bkJobMigrate: "迁移",
    bkJobPurge: "清理",
    bkJobCancel: "取消",
    bkJobCancelled: "已取消任务",
    bkJobStatusRunning: "进行中",
    bkJobStatusDone: "已完成",
    bkJobStatusFailed: "失败",
    bkJobStatusCancelled: "已取消",
    bkJobProgress: "已处理 {done} 个 · {bytes} · 跳过 {skipped} · 用户 {uDone}/{uTotal}",
    bkJobStarted: "已启动后台任务",
    bkAddS3Title: "添加 / 更新 S3 配置",
    bkName: "显示名称",
    bkEndpoint: "Endpoint 地址",
    bkBucket: "Bucket 名称",
    bkPrefix: "存储前缀（必填）",
    bkPrefixRequired: "存储前缀（Prefix）为必填项，例如 cloudcove/",
    bkRegion: "Region",
    bkAk: "Access Key ID",
    bkSk: "Secret Access Key（更新时留空则保留原密钥）",
    bkPathStyle: "强制 Path-Style URL（MinIO / B2 / OCI 建议勾选）",
    bkTest: "测试连通性",
    bkSave: "保存配置",
    bkDeleteProfile: "移除配置",
    bkConfirmDeleteProfile: "确定移除 S3 配置「{name}」吗？不会删除云端桶内数据。",
    bkTestOk: "连接成功（{ms} ms）",
    bkSaved: "S3 配置已保存",
    bkNoR2Hint: "提示：如需从 S3 切回 R2，部署 Worker 时需保留 R2（OBJECTS）绑定。",
    btnShares: "外链与图床",
    btnShare: "分享",
    shModalTitle: "外链分享 · {name}",
    shHubTitle: "外链与图床",
    shTabLinks: "外链列表",
    shTabImages: "图床与 API",
    shDisabledWarn: "外链分享与图床功能仅在 R2 或外部 S3 模式下可用（DO Blobs 模式下已禁用）。",
    shExpiryLabel: "有效期",
    shExp1h: "1 小时",
    shExp1d: "1 天",
    shExp7d: "7 天",
    shExp30d: "30 天",
    shExpPerm: "永久",
    shForceDownload: "强制作为附件下载",
    shCreateLink: "生成外链",
    shLinkCreated: "外链已生成",
    shRevoke: "撤销",
    shRevoked: "已撤销",
    shConfirmRevoke: "确定撤销该外链吗？已嵌入外部的图片或链接将失效。",
    shCopyUrl: "复制链接",
    shCopyToken: "复制令牌",
    shCopyMd: "复制 Markdown",
    shCopyHtml: "复制 HTML",
    shCopyPicgo: "复制 PicGo 配置",
    shCopied: "已复制",
    shNoLinks: "暂无有效外链。",
    shPermanent: "永久",
    shExpired: "已过期",
    shExpiresAt: "到期：{time}",
    shWidth: "缩放",
    shOrig: "原图",
    shQuality: "质量",
    shNoImagesBinding: "当前服务端未绑定 Cloudflare IMAGES，缩放/质量参数将自动降级返回原图。",
    shImagesBindingOn: "已启用 Cloudflare IMAGES 按需缩放与缓存（比例：25%/50%/75%/200%，质量：75/90）。",
    shUploadTitle: "快速上传图片",
    shUploadBtn: "上传并生成外链",
    shUploading: "上传中...",
    shUploadDone: "图片上传成功",
    shTargetLib: "目标资料库",
    shPrefix: "目录前缀（可选）",
    shTokensTitle: "上传令牌（PicGo / API）",
    shTokenName: "令牌名称",
    shCreateToken: "生成令牌",
    shTokenOnceWarn: "请立即复制保存该令牌，关闭后将不再显示。",
    shTokenRevoked: "令牌已撤销",
    shNoTokens: "暂无上传令牌。",
    shPicgoTitle: "PicGo 自定义图床配置",
    shNoLibs: "请先创建一个资料库后再上传图片。",
    shPickImageFirst: "请先选择要上传的图片文件。",
    shLastUsed: "最近使用：{time}",
    shNeverUsed: "尚未使用",
    shConfirmRevokeToken: "确定撤销上传令牌「{name}」吗？",
    shPasteHint: "提示：打开本标签页时也可以直接按 Ctrl/Cmd+V 粘贴截图上传。",
  },
};

const SVG_NS = "http://www.w3.org/2000/svg";
function makeIcon(paths, opts = {}) {
  const svg = document.createElementNS(SVG_NS, "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  svg.setAttribute("class", opts.cls || "ico");
  svg.setAttribute("fill", opts.fill || "none");
  svg.setAttribute("stroke", opts.stroke || "currentColor");
  svg.setAttribute("stroke-width", String(opts.sw || 1.9));
  svg.setAttribute("stroke-linecap", "round");
  svg.setAttribute("stroke-linejoin", "round");
  for (const d of paths) {
    const p = document.createElementNS(SVG_NS, "path");
    p.setAttribute("d", d);
    svg.append(p);
  }
  return svg;
}

function fileIconChip(kind, name) {
  const chip = document.createElement("span");
  if (kind === "dir") {
    chip.className = "file-chip dir";
    chip.append(makeIcon(["M3 7a2 2 0 0 1 2-2h4.2l2 2H19a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"], { fill: "currentColor", stroke: "none" }));
    return chip;
  }
  const ext = (name.split(".").pop() || "").toLowerCase();
  if (ext === "pdf") {
    chip.className = "file-chip pdf";
    chip.append(makeIcon(["M14 2H7a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V7z", "M14 2v5h5", "M9 13h6", "M9 17h4"]));
  } else if (["png","jpg","jpeg","gif","webp","svg","bmp","heic","avif"].includes(ext)) {
    chip.className = "file-chip img";
    chip.append(makeIcon(["M5 4h14a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z", "M8.5 10a1.5 1.5 0 1 0 0-3 1.5 1.5 0 0 0 0 3z", "M21 15l-5-5L5 20"]));
  } else if (["zip","tar","gz","tgz","rar","7z","bz2","xz"].includes(ext)) {
    chip.className = "file-chip arc";
    chip.append(makeIcon(["M4 7a2 2 0 0 1 2-2h12a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2z", "M10 5v14", "M10 9h2", "M10 13h2"]));
  } else if (["md","txt","json","xml","csv","yaml","yml","js","ts","rs","py","css","html","log","toml","sh","doc","docx"].includes(ext)) {
    chip.className = "file-chip doc";
    chip.append(makeIcon(["M14 2H7a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V7z", "M14 2v5h5", "M9 13h6", "M9 17h6"]));
  } else {
    chip.className = "file-chip bin";
    chip.append(makeIcon(["M14 2H7a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V7z", "M14 2v5h5"]));
  }
  return chip;
}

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

function readInitialTheme() {
  const cur = document.documentElement.dataset.theme;
  if (cur === "light" || cur === "dark") return cur;
  try {
    const saved = localStorage.getItem(THEME_KEY);
    if (saved === "light" || saved === "dark") return saved;
  } catch {}
  return window.matchMedia && window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
}

const LOADING_OVERLAY_DELAY_MS = 250;
const DIR_CACHE_MAX = 60;
const DIR_CACHE_TTL_MS = 5 * 60_000;

const state = {
  lang: readSavedLang() || (SERVER_LANG === "zh" ? "zh" : "en"),
  theme: readInitialTheme(),
  mode: "login",
  me: null,
  libs: [],
  lib: null,
  path: "",
  items: [],
  itemsPath: "",
  itemsLibId: null,
  headCommit: null,
  dirCache: new Map(),
  loading: false,
  loadingKey: "",
  loadingOverlay: false,
  loadingTimer: null,
  pendingLibId: null,
  listReqId: 0,
  listAbort: null,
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

function updateThemeButtons() {
  document.documentElement.dataset.theme = state.theme;
  const isDark = state.theme === "dark";
  const label = isDark ? t("themeDark") : t("themeLight");
  const tip = isDark ? t("switchThemeToLight") : t("switchThemeToDark");
  for (const id of ["btnThemeAuth", "btnThemeApp"]) {
    const btn = $(id);
    if (!btn) continue;
    btn.innerHTML = "";
    const icon = isDark
      ? makeIcon(["M21 12.8A9 9 0 1 1 11.2 3a7 7 0 0 0 9.8 9.8Z"])
      : makeIcon(["M12 16a4 4 0 1 0 0-8 4 4 0 0 0 0 8Z", "M12 2v2", "M12 20v2", "m4.93 4.93 1.41 1.41", "m17.66 17.66 1.41 1.41", "M2 12h2", "M20 12h2", "m6.34 17.66-1.41 1.41", "m19.07 4.93-1.41 1.41"]);
    const span = document.createElement("span");
    span.textContent = label;
    btn.append(icon, span);
    btn.title = tip;
    btn.setAttribute("aria-label", tip);
  }
}

function toggleTheme() {
  state.theme = state.theme === "dark" ? "light" : "dark";
  try { localStorage.setItem(THEME_KEY, state.theme); } catch {}
  updateThemeButtons();
}

$("btnThemeAuth").onclick = toggleTheme;
$("btnThemeApp").onclick = toggleTheme;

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
  updateThemeButtons();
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
$("modalClose").onclick = () => { stopBkPoll(); stopSharePaste(); state.modalRenderer = null; $("modal").close(); };
$("modal").onclose = () => { stopBkPoll(); stopSharePaste(); state.modalRenderer = null; };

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
  if (state.listAbort) { state.listAbort.abort(); state.listAbort = null; }
  state.listReqId++;
  clearLoadingTimer();
  invalidateDirCache();
  state.me = null; state.lib = null; state.path = ""; state.items = []; state.itemsPath = ""; state.itemsLibId = null; state.headCommit = null;
  state.loading = false; state.loadingKey = ""; state.pendingLibId = null; state.searchQuery = ""; state.searchTruncated = false;
  syncLoadingOverlay();
  $("searchInput").value = "";
  $("appView").classList.add("hidden");
  $("authView").classList.remove("hidden");
};

$("btnSettings").onclick = () => {
  const pwd = { old: "", next: "", confirm: "", err: "", busy: false };
  showModal(() => t("settingsTitle"), (el) => {
    const davSec = document.createElement("div");
    const h1 = document.createElement("h4"); h1.style.margin = "0 0 8px"; h1.style.fontSize = "13.5px"; h1.style.fontWeight = "600"; h1.textContent = t("davTitle");
    const p1 = document.createElement("p"); p1.style.marginTop = "0"; p1.className = "muted"; p1.textContent = t("davDesc");
    const c1 = document.createElement("code"); c1.className = "box"; c1.textContent = state.me.webdav_url;
    const b1 = document.createElement("button"); b1.className = "sm primary"; b1.textContent = t("davCopyAll");
    b1.onclick = () => { navigator.clipboard?.writeText(c1.textContent); toast(t("davCopiedAll")); };
    davSec.append(h1, p1, c1, b1);
    if (state.lib) {
      const subParts = (state.path || "").split("/").filter(Boolean);
      const inFolder = subParts.length > 0;
      const targetName = inFolder ? state.lib.name + "/" + subParts.join("/") : state.lib.name;
      const targetPart = "/" + [state.lib.name, ...subParts].map(encodeURIComponent).join("/");
      const p2 = document.createElement("p"); p2.className = "muted"; p2.style.marginTop = "16px";
      p2.textContent = t(inFolder ? "davFolderDesc" : "davSingleDesc", { name: targetName });
      const c2 = document.createElement("code"); c2.className = "box"; c2.textContent = state.me.webdav_url + targetPart;
      const b2 = document.createElement("button"); b2.className = "sm"; b2.textContent = t(inFolder ? "davCopyFolder" : "davCopySingle");
      b2.onclick = () => { navigator.clipboard?.writeText(c2.textContent); toast(t(inFolder ? "davCopiedFolder" : "davCopiedSingle")); };
      davSec.append(p2, c2, b2);
    }

    const pwdSec = document.createElement("div"); pwdSec.className = "bk-section";
    const h2 = document.createElement("h4"); h2.textContent = t("pwdTitle");
    const hint = document.createElement("p"); hint.className = "muted"; hint.style.marginTop = "0"; hint.style.fontSize = "12.5px"; hint.textContent = t("pwdHint");
    const form = document.createElement("form");
    const mkField = (labelKey, key, autoComplete) => {
      const wrap = document.createElement("div"); wrap.className = "field";
      const lbl = document.createElement("label"); lbl.textContent = t(labelKey);
      const inp = document.createElement("input"); inp.type = "password"; inp.autocomplete = autoComplete; inp.value = pwd[key];
      inp.oninput = () => { pwd[key] = inp.value; };
      wrap.append(lbl, inp);
      return wrap;
    };
    const fOld = mkField("pwdOld", "old", "current-password");
    const fNew = mkField("pwdNew", "next", "new-password");
    const fCfg = mkField("pwdConfirm", "confirm", "new-password");
    const errEl = document.createElement("div"); errEl.className = "err"; errEl.textContent = pwd.err;
    const submitBtn = document.createElement("button"); submitBtn.type = "submit"; submitBtn.className = "sm primary"; submitBtn.disabled = pwd.busy;
    submitBtn.textContent = t(pwd.busy ? "pwdSaving" : "pwdSubmit");
    form.onsubmit = async (e) => {
      e.preventDefault();
      if (pwd.busy) return;
      if (!pwd.old || !pwd.next || !pwd.confirm) { pwd.err = t("pwdEmpty"); errEl.textContent = pwd.err; return; }
      if (pwd.next.length < 6 || pwd.next.length > 128) { pwd.err = t("pwdLen"); errEl.textContent = pwd.err; return; }
      if (pwd.next !== pwd.confirm) { pwd.err = t("pwdMismatch"); errEl.textContent = pwd.err; return; }
      pwd.err = ""; pwd.busy = true; errEl.textContent = ""; submitBtn.disabled = true; submitBtn.textContent = t("pwdSaving");
      try {
        await api("/v1/auth/password", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ old_password: pwd.old, new_password: pwd.next }),
        });
        pwd.old = ""; pwd.next = ""; pwd.confirm = "";
        fOld.querySelector("input").value = "";
        fNew.querySelector("input").value = "";
        fCfg.querySelector("input").value = "";
        toast(t("pwdChanged"));
      } catch (err) {
        pwd.err = err.message;
        errEl.textContent = pwd.err;
      } finally {
        pwd.busy = false;
        submitBtn.disabled = false;
        submitBtn.textContent = t("pwdSubmit");
      }
    };
    form.append(fOld, fNew, fCfg, errEl, submitBtn);
    pwdSec.append(h2, hint, form);
    el.append(davSec, pwdSec);
  });
};

function getStorageBreakdown() {
  if (!state.me) return { cur: 0, hist: 0, used: 0, quota: 1 };
  const used = (state.me.usage.current || 0) + (state.me.usage.history || 0);
  const quota = state.me.usage.quota || 1;
  let hist = Math.min(used, state.me.usage.history || 0);
  if (state.libs && state.libs.length) {
    const liveSum = state.libs.reduce((sum, l) => sum + (l.bytes || 0), 0);
    hist = Math.min(used, Math.max(hist, Math.max(0, used - liveSum)));
  }
  const cur = Math.max(0, used - hist);
  return { cur, hist, used, quota };
}

function renderQuotaPill() {
  if (!state.me) return;
  const { cur, hist, used, quota } = getStorageBreakdown();
  $("quotaText").textContent = fmtBytes(used) + " / " + fmtBytes(quota);
  const curPct = Math.min(100, (cur / quota) * 100);
  const histPct = Math.min(100 - curPct, (hist / quota) * 100);
  $("quotaBar").style.width = curPct.toFixed(1) + "%";
  $("quotaHistBar").style.width = histPct.toFixed(1) + "%";
  $("btnStorage").title = t("quotaTooltip", { cur: fmtBytes(cur), hist: fmtBytes(hist), quota: fmtBytes(quota) });
}

async function refreshStorageDetail() {
  try {
    state.storageDetail = await api("/v1/me/storage");
    renderQuotaPill();
    if (state.modalRenderer) state.modalRenderer();
  } catch {
    state.storageDetail = null;
  }
}

$("btnStorage").onclick = () => {
  if (!state.me) return;
  state.storageDetail = undefined;
  showModal(() => t("storageTitle"), (el) => {
    const d = state.storageDetail;
    const base = getStorageBreakdown();
    const cur = d ? d.current : base.cur;
    const hist = d ? (d.history + (d.reclaimable || 0)) : base.hist;
    const used = d ? d.used : base.used;
    const quota = d ? (d.quota || 1) : base.quota;
    const curPct = Math.min(100, (cur / quota) * 100);
    const histPct = Math.min(100 - curPct, (hist / quota) * 100);
    const bar = document.createElement("div"); bar.className = "storage-bar";
    const sCur = document.createElement("i"); sCur.style.width = curPct.toFixed(1) + "%";
    const sHist = document.createElement("i"); sHist.className = "hist"; sHist.style.width = histPct.toFixed(1) + "%";
    bar.append(sCur, sHist);
    const grid = document.createElement("div"); grid.className = "storage-grid";
    const stat = (label, val, dotCls) => {
      const box = document.createElement("div"); box.className = "storage-stat";
      const k = document.createElement("div"); k.className = "k";
      if (dotCls) { const dot = document.createElement("span"); dot.className = "dot " + dotCls; k.append(dot); }
      k.append(document.createTextNode(label));
      const v = document.createElement("div"); v.className = "v mono"; v.textContent = val;
      box.append(k, v); return box;
    };
    grid.append(
      stat(t("storageCurrent"), fmtBytes(cur), "cur"),
      stat(t("storageHistory"), fmtBytes(hist), "hist"),
      stat(t("storageTotal"), fmtBytes(used) + " / " + fmtBytes(quota), ""),
    );
    const desc = document.createElement("p"); desc.className = "muted"; desc.style.fontSize = "13px"; desc.style.margin = "0";
    desc.textContent = t("storageDesc");
    el.append(bar, grid, desc);

    if (d && d.reclaimable > 0) {
      const note = document.createElement("p"); note.className = "muted"; note.style.fontSize = "12.5px"; note.style.margin = "8px 0 0";
      note.textContent = t("storageReclaimableNote", { bytes: fmtBytes(d.reclaimable) });
      el.append(note);
    }

    const libsToShow = d?.libraries || state.libs || [];
    if (libsToShow.length) {
      const box = document.createElement("div");
      box.style.marginTop = "12px"; box.style.padding = "10px 12px"; box.style.borderRadius = "12px";
      box.style.background = "var(--surface-low)"; box.style.border = "1px solid var(--border)";
      const head = document.createElement("div"); head.className = "muted"; head.style.fontSize = "12px"; head.style.marginBottom = "6px";
      head.textContent = d === undefined ? t("storageLoading") : t("storageByLib");
      box.append(head);
      for (const lib of libsToShow) {
        const row = document.createElement("div");
        row.style.display = "flex"; row.style.alignItems = "center"; row.style.justifyContent = "space-between";
        row.style.gap = "8px"; row.style.padding = "4px 0";
        const left = document.createElement("div"); left.style.fontSize = "13px";
        const nm = document.createElement("strong"); nm.textContent = lib.name + " ";
        const meta = document.createElement("span"); meta.className = "muted mono"; meta.style.fontSize = "12px";
        if (d) {
          meta.textContent = lib.history_commits > 0
            ? t("storageLibHistory", { bytes: fmtBytes(lib.history_bytes || 0), commits: lib.history_commits })
            : t("storageNoHistory");
        } else {
          meta.textContent = fmtBytes(lib.bytes || 0);
        }
        left.append(nm, meta);
        const btn = document.createElement("button"); btn.className = "xs"; btn.textContent = t("btnClearLibHistory");
        if (d && !lib.history_commits) btn.disabled = true;
        btn.onclick = async () => {
          if (!confirm(t("confirmClearLibHistory", { name: lib.name }))) return;
          btn.disabled = true;
          try {
            const res = await api("/v1/libraries/" + lib.id + "/history/clear", { method: "POST" });
            if (res.usage && state.me) state.me.usage = res.usage;
            await refreshMe();
            await refreshStorageDetail();
            toast(t("toastLibHistoryCleared", { commits: res.clearedCommits || 0, freed: fmtBytes(res.freedBytes || 0) }));
          } catch (err) { toast(err.message); btn.disabled = false; }
        };
        row.append(left, btn); box.append(row);
      }
      el.append(box);
    }

    const actions = document.createElement("div"); actions.className = "storage-actions";
    const runCleanup = async (clearHistory, btn) => {
      if (clearHistory && !confirm(t("confirmClearAllHistory"))) return;
      btn.disabled = true;
      try {
        const res = await api("/v1/me/gc", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ grace_ms: 0, clear_history: clearHistory }),
        });
        if (res.usage && state.me) state.me.usage = res.usage;
        await refreshMe();
        await refreshStorageDetail();
        toast(t("toastReclaimed", { freed: fmtBytes(res.freedBytes || 0) }));
      } catch (err) {
        toast(err.message);
      } finally {
        btn.disabled = false;
      }
    };
    const btnGc = document.createElement("button"); btnGc.className = "sm"; btnGc.textContent = t("btnReclaimNow");
    btnGc.onclick = () => runCleanup(false, btnGc);
    const btnClear = document.createElement("button"); btnClear.className = "sm danger"; btnClear.textContent = t("btnClearAllHistory");
    btnClear.onclick = () => runCleanup(true, btnClear);
    actions.append(btnGc, btnClear);
    if (state.me && state.me.user && state.me.user.role === "admin") {
      const btnBk = document.createElement("button"); btnBk.className = "sm soft"; btnBk.textContent = t("bkTitle");
      btnBk.onclick = () => openBackendModal();
      actions.append(btnBk);
    }
    el.append(actions);
  });
  void refreshStorageDetail();
};

function applyMe(data) {
  state.me = data;
  const display = state.me.user.display_name || state.me.user.username;
  $("userLabel").textContent = display;
  $("userAvatar").textContent = (display || "U").slice(0, 1).toUpperCase();
  const badge = $("storageBadge");
  const labelText = state.me.storage === "r2" ? "R2" : state.me.storage === "s3" ? "S3" : "DO Blobs";
  badge.innerHTML = "";
  badge.append(document.createTextNode(labelText));
  if (state.me.user.role === "admin") {
    badge.className = "badge-btn";
    badge.setAttribute("role", "button");
    badge.tabIndex = 0;
    badge.title = t("bkTitle");
    badge.append(makeIcon([
      "M12 15.5a3.5 3.5 0 1 0 0-7 3.5 3.5 0 0 0 0 7Z",
      "M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09a1.65 1.65 0 0 0-1-1.51 1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09a1.65 1.65 0 0 0 1.51-1 1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33h.01a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51h.01a1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82v.01a1.65 1.65 0 0 0 1.51 1H21a2 2 0 1 1 0 4h-.09a1.65 1.65 0 0 0-1.51 1Z",
    ], { sw: 1.8 }));
    badge.onclick = () => openBackendModal();
    badge.onkeydown = (e) => { if (e.key === "Enter" || e.key === " ") { e.preventDefault(); openBackendModal(); } };
  } else {
    badge.className = "badge";
    badge.removeAttribute("role");
    badge.removeAttribute("tabindex");
    badge.title = "";
    badge.onclick = null;
    badge.onkeydown = null;
  }
  renderQuotaPill();
}

async function refreshMe() {
  applyMe(await api("/v1/me"));
}

let bkPollTimer = null;
function stopBkPoll() {
  if (bkPollTimer) { clearTimeout(bkPollTimer); bkPollTimer = null; }
}

function openBackendModal() {
  let latest = null;
  let draft = { name: "", endpoint: "", bucket: "", prefix: "cloudcove/", region: "auto", access_key_id: "", secret_access_key: "", force_path_style: true };
  let includeUnmigrated = {};
  let loading = true;

  const loadData = async () => {
    try {
      latest = await api("/v1/admin/storage");
      loading = false;
      if (state.modalRenderer) state.modalRenderer();
      stopBkPoll();
      const running = (latest.jobs || []).some((j) => j.status === "running");
      if (running && $("modal").open) {
        bkPollTimer = setTimeout(() => { void loadData(); }, 2000);
      }
    } catch (err) {
      loading = false;
      toast(err.message);
    }
  };

  showModal(() => t("bkTitle"), (el) => {
    const desc = document.createElement("p"); desc.className = "muted"; desc.style.marginTop = "0"; desc.style.fontSize = "12.5px";
    desc.textContent = t("bkDesc");
    el.append(desc);

    if (loading || !latest) {
      const p = document.createElement("div"); p.className = "muted"; p.textContent = t("storageLoading");
      el.append(p);
      return;
    }

    if (!latest.capabilities || !latest.capabilities.has_r2) {
      const hint = document.createElement("p"); hint.className = "muted"; hint.style.fontSize = "12px"; hint.style.margin = "0 0 10px";
      hint.textContent = t("bkNoR2Hint");
      el.append(hint);
    }

    const busyJob = (latest.jobs || []).some((j) => j.status === "running");
    const profilesById = new Map((latest.profiles || []).map((p) => [p.id, p]));

    for (const bk of latest.backends || []) {
      const card = document.createElement("div");
      card.className = "bk-card" + (bk.active ? " active" : "");

      const left = document.createElement("div");
      const title = document.createElement("div"); title.style.fontWeight = "600";
      title.textContent = bk.label + " ";
      const prof = profilesById.get(bk.id);
      const idSpan = document.createElement("span"); idSpan.className = "mono muted"; idSpan.style.fontSize = "11.5px";
      idSpan.textContent = "(" + bk.id + (prof && prof.prefix ? " · " + prof.prefix : "") + ")";
      title.append(idSpan);
      if (bk.active) {
        const tag = document.createElement("span"); tag.className = "badge"; tag.style.marginLeft = "6px"; tag.textContent = t("bkActive");
        title.append(tag);
      } else if (!bk.available) {
        const tag = document.createElement("span"); tag.className = "badge"; tag.style.marginLeft = "6px"; tag.textContent = t("bkUnavailable");
        title.append(tag);
      }
      const meta = document.createElement("div"); meta.className = "bk-meta mono";
      meta.textContent = t("bkStatsLine", {
        pCount: bk.primary_count,
        pBytes: fmtBytes(bk.primary_bytes),
        cCount: bk.copy_count,
        cBytes: fmtBytes(bk.copy_bytes),
      });
      left.append(title, meta);

      const right = document.createElement("div"); right.className = "bk-actions";
      if (!bk.active && bk.available) {
        const btnSw = document.createElement("button"); btnSw.className = "sm primary"; btnSw.textContent = t("bkSwitch");
        btnSw.onclick = async () => {
          if (!confirm(t("bkConfirmSwitch", { name: bk.label }))) return;
          btnSw.disabled = true;
          try {
            await api("/v1/admin/storage/switch", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ backend_id: bk.id }) });
            await refreshMe();
            renderFiles();
            toast(t("bkSwitched", { name: bk.label }));
            await loadData();
          } catch (err) { toast(err.message); btnSw.disabled = false; }
        };
        right.append(btnSw);
      }
      if (!bk.active && bk.primary_count > 0) {
        const btnMig = document.createElement("button"); btnMig.className = "sm soft"; btnMig.textContent = t("bkMigrateToActive");
        btnMig.disabled = busyJob || !bk.available;
        btnMig.onclick = async () => {
          if (!confirm(t("bkConfirmMigrate", { name: bk.label }))) return;
          btnMig.disabled = true;
          try {
            await api("/v1/admin/storage/migrate", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ source_backend: bk.id }) });
            toast(t("bkJobStarted"));
            await loadData();
          } catch (err) { toast(err.message); btnMig.disabled = false; }
        };
        right.append(btnMig);
      }
      if (!bk.active && (bk.copy_count > 0 || bk.primary_count > 0)) {
        const chkWrap = document.createElement("label"); chkWrap.className = "bk-check";
        const chk = document.createElement("input"); chk.type = "checkbox"; chk.checked = Boolean(includeUnmigrated[bk.id]);

        const btnPurge = document.createElement("button"); btnPurge.className = "sm danger"; btnPurge.textContent = t("bkDeleteOld");
        const syncPurgeBtn = () => {
          btnPurge.disabled = busyJob || !bk.available || (!includeUnmigrated[bk.id] && bk.copy_count === 0);
        };
        chk.onchange = () => { includeUnmigrated[bk.id] = chk.checked; syncPurgeBtn(); };
        syncPurgeBtn();
        chkWrap.append(chk, document.createTextNode(t("bkIncludeUnmigrated")));
        btnPurge.onclick = async () => {
          const all = Boolean(includeUnmigrated[bk.id]);
          const msg = all ? t("bkConfirmPurgeAll", { name: bk.label }) : t("bkConfirmPurgeCopies", { name: bk.label });
          if (!confirm(msg)) return;
          btnPurge.disabled = true;
          try {
            await api("/v1/admin/storage/purge", {
              method: "POST",
              headers: { "Content-Type": "application/json" },
              body: JSON.stringify({ backend: bk.id, include_unmigrated: all }),
            });
            toast(t("bkJobStarted"));
            await loadData();
          } catch (err) { toast(err.message); btnPurge.disabled = false; }
        };
        const purgeRow = document.createElement("div"); purgeRow.style.width = "100%"; purgeRow.style.display = "flex"; purgeRow.style.justifyContent = "space-between"; purgeRow.style.alignItems = "center"; purgeRow.style.gap = "8px"; purgeRow.style.marginTop = "4px";
        purgeRow.append(chkWrap, btnPurge);
        card.append(left, right, purgeRow);
      } else {
        card.append(left, right);
      }

      if (prof && !prof.from_env && !bk.active) {
        const btnDelProf = document.createElement("button"); btnDelProf.className = "xs ghost"; btnDelProf.textContent = t("bkDeleteProfile");
        btnDelProf.onclick = async () => {
          if (!confirm(t("bkConfirmDeleteProfile", { name: bk.label }))) return;
          try {
            await api("/v1/admin/storage/profiles/" + encodeURIComponent(prof.id), { method: "DELETE" });
            await loadData();
          } catch (err) { toast(err.message); }
        };
        right.append(btnDelProf);
      }
      el.append(card);
    }

    if ((latest.jobs || []).length) {
      const sec = document.createElement("div"); sec.className = "bk-section";
      const h = document.createElement("h4"); h.textContent = t("bkJobTitle");
      sec.append(h);
      for (const j of latest.jobs.slice(0, 5)) {
        const box = document.createElement("div"); box.className = "job-box";
        const top = document.createElement("div"); top.style.display = "flex"; top.style.justifyContent = "space-between"; top.style.alignItems = "center";
        const stMap = { running: t("bkJobStatusRunning"), done: t("bkJobStatusDone"), failed: t("bkJobStatusFailed"), cancelled: t("bkJobStatusCancelled") };
        const label = document.createElement("strong");
        label.textContent = (j.kind === "migrate" ? t("bkJobMigrate") : t("bkJobPurge")) + " (" + j.source_backend + (j.target_backend ? " → " + j.target_backend : "") + ") · " + (stMap[j.status] || j.status);
        top.append(label);
        if (j.status === "running") {
          const btnCancel = document.createElement("button"); btnCancel.className = "xs danger"; btnCancel.textContent = t("bkJobCancel");
          btnCancel.onclick = async () => {
            try {
              await api("/v1/admin/storage/jobs/cancel", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ job_id: j.id }) });
              toast(t("bkJobCancelled"));
              await loadData();
            } catch (err) { toast(err.message); }
          };
          top.append(btnCancel);
        }
        const prog = document.createElement("div"); prog.className = "muted mono"; prog.style.marginTop = "4px";
        prog.textContent = t("bkJobProgress", {
          done: j.objects_done || 0,
          bytes: fmtBytes(j.bytes_done || 0),
          skipped: j.skipped || 0,
          uDone: j.users_done || 0,
          uTotal: j.users_total || 0,
        });
        box.append(top, prog);
        if (j.error) {
          const er = document.createElement("div"); er.className = "err"; er.style.margin = "4px 0 0"; er.textContent = j.error;
          box.append(er);
        }
        sec.append(box);
      }
      el.append(sec);
    }

    const formSec = document.createElement("div"); formSec.className = "bk-section";
    const fh = document.createElement("h4"); fh.textContent = t("bkAddS3Title");
    const form = document.createElement("div"); form.className = "bk-form";
    const mkInput = (labelKey, field, type, cls, opts) => {
      const wrap = document.createElement("div"); if (cls) wrap.className = cls;
      const lb = document.createElement("label"); lb.textContent = t(labelKey);
      const inp = document.createElement("input");
      inp.type = type || "text";
      inp.name = "cc-s3-" + field;
      inp.autocomplete = type === "password" ? "new-password" : "off";
      inp.setAttribute("data-1p-ignore", "");
      inp.setAttribute("data-lpignore", "true");
      if (opts && opts.placeholder) inp.placeholder = opts.placeholder;
      if (opts && opts.required) inp.required = true;
      inp.value = draft[field] || "";
      inp.oninput = () => { draft[field] = inp.value; };
      wrap.append(lb, inp);
      return wrap;
    };
    form.append(
      mkInput("bkName", "name", "text"),
      mkInput("bkRegion", "region", "text"),
      mkInput("bkEndpoint", "endpoint", "text", "full"),
      mkInput("bkBucket", "bucket", "text"),
      mkInput("bkPrefix", "prefix", "text", "", { placeholder: "cloudcove/", required: true }),
      mkInput("bkAk", "access_key_id", "text"),
      mkInput("bkSk", "secret_access_key", "password"),
    );
    const psWrap = document.createElement("label"); psWrap.className = "bk-check full";
    const psChk = document.createElement("input"); psChk.type = "checkbox"; psChk.checked = draft.force_path_style !== false;
    psChk.onchange = () => { draft.force_path_style = psChk.checked; };
    psWrap.append(psChk, document.createTextNode(t("bkPathStyle")));
    form.append(psWrap);

    const formBtns = document.createElement("div"); formBtns.className = "bk-actions full"; formBtns.style.marginTop = "4px";
    const btnTest = document.createElement("button"); btnTest.className = "sm"; btnTest.textContent = t("bkTest");
    btnTest.onclick = async () => {
      if (!String(draft.prefix || "").trim()) { toast(t("bkPrefixRequired")); return; }
      btnTest.disabled = true;
      try {
        const res = await api("/v1/admin/storage/test", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(draft) });
        toast(t("bkTestOk", { ms: res.latency_ms }));
      } catch (err) { toast(err.message); } finally { btnTest.disabled = false; }
    };
    const btnSave = document.createElement("button"); btnSave.className = "sm primary"; btnSave.textContent = t("bkSave");
    btnSave.onclick = async () => {
      if (!String(draft.prefix || "").trim()) { toast(t("bkPrefixRequired")); return; }
      btnSave.disabled = true;
      try {
        await api("/v1/admin/storage/profiles", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(draft) });
        draft = { name: "", endpoint: "", bucket: "", prefix: "cloudcove/", region: "auto", access_key_id: "", secret_access_key: "", force_path_style: true };
        toast(t("bkSaved"));
        await loadData();
      } catch (err) { toast(err.message); } finally { btnSave.disabled = false; }
    };
    formBtns.append(btnTest, btnSave);
    form.append(formBtns);
    formSec.append(fh, form);
    el.append(formSec);
  });

  void loadData();
}

function applyLibs(data) {
  state.libs = data.libraries;
  if (state.lib) state.lib = state.libs.find((l) => l.id === state.lib.id) || null;
  if (!state.lib && state.libs.length) state.lib = state.libs[0];
  renderQuotaPill();
  renderLibs();
}

async function refreshLibs() {
  applyLibs(await api("/v1/libraries"));
  await refreshFiles();
}

function renderLibs() {
  const list = $("libList"); list.innerHTML = "";
  if (!state.libs.length) {
    const p = document.createElement("div"); p.className = "muted"; p.style.padding = "12px 8px"; p.style.fontSize = "12.5px"; p.textContent = t("noLibs");
    list.append(p); return;
  }
  const activeLibId = state.pendingLibId ?? state.lib?.id;
  for (const lib of state.libs) {
    const row = document.createElement("div");
    row.className = "lib-item" + (activeLibId === lib.id ? " active" : "");
    const name = document.createElement("span"); name.className = "lib-name";
    const ico = makeIcon(["M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"]);
    const txt = document.createElement("span"); txt.textContent = lib.name;
    name.append(ico, txt);
    name.onclick = () => navigateTo(lib, "");
    const ops = document.createElement("span"); ops.className = "lib-ops";
    const ren = document.createElement("button"); ren.className = "icon-btn"; ren.type = "button";
    ren.title = t("btnRenameShort"); ren.setAttribute("aria-label", t("btnRenameShort"));
    ren.append(makeIcon(["M17 3a2.83 2.83 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5Z"]));
    ren.onclick = async (e) => {
      e.stopPropagation();
      const next = prompt(t("promptRenameLib"), lib.name);
      if (!next || next.trim() === lib.name) return;
      try { await api("/v1/libraries/" + lib.id, { method: "PATCH", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name: next.trim() }) }); await refreshLibs(); toast(t("toastRenamed")); } catch (err) { toast(err.message); }
    };
    const del = document.createElement("button"); del.className = "icon-btn danger"; del.type = "button";
    del.title = t("btnDeleteShort"); del.setAttribute("aria-label", t("btnDeleteShort"));
    del.append(makeIcon(["M3 6h18", "M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6", "M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"]));
    del.onclick = async (e) => {
      e.stopPropagation();
      if (!confirm(t("confirmDeleteLib", { name: lib.name }))) return;
      try { await api("/v1/libraries/" + lib.id, { method: "DELETE" }); invalidateDirCache(lib.id); if (state.lib?.id === lib.id) { state.lib = null; state.path = ""; state.items = []; state.itemsPath = ""; state.itemsLibId = null; state.headCommit = null; clearSearchState(); } await refreshLibs(); await refreshMe(); toast(t("toastDeletedLib")); } catch (err) { toast(err.message); }
    };
    ops.append(ren, del); row.append(name, ops); list.append(row);
  }
}

$("btnNewLib").onclick = async () => {
  const name = prompt(t("promptNewLib"));
  if (!name || !name.trim()) return;
  try {
    const lib = await api("/v1/libraries", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ name: name.trim() }) });
    state.lib = lib; state.path = ""; state.items = []; state.itemsPath = ""; state.itemsLibId = null; clearSearchState();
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

const CC_DRAG_MIME = "application/x-cloudcove-entry";
let draggingEntry = null;

function isInvalidMoveTarget(srcLibId, srcPath, srcKind, dstLibId, dstDir) {
  if (srcLibId === dstLibId) {
    if (dstDir === parentDirOf(srcPath)) return "same";
    if (srcKind === "dir" && (dstDir === srcPath || dstDir.startsWith(srcPath + "/"))) return "self";
  }
  return null;
}

function clearDropHighlights() {
  for (const node of document.querySelectorAll(".drop-target")) node.classList.remove("drop-target");
}

async function moveEntryTo(srcLibId, srcPath, srcName, dstLibId, dstDir) {
  const to = dstDir ? dstDir + "/" + srcName : srcName;
  const payload = { from: srcPath, to };
  if (dstLibId !== srcLibId) payload.to_library = dstLibId;
  await api("/v1/libraries/" + srcLibId + "/fs/move", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify(payload),
  });
  const dstLabel = dstDir ? "/" + dstDir : "/";
  invalidateDirCache(srcLibId);
  if (dstLibId !== srcLibId) {
    invalidateDirCache(dstLibId);
    const dstLib = state.libs.find((l) => l.id === dstLibId);
    await refreshLibs();
    toast(t("toastMovedCrossLib", { name: srcName, lib: dstLib ? dstLib.name : dstLibId, dst: dstLabel }));
  } else {
    await refreshFiles({ force: true });
    toast(t("toastMoved", { name: srcName, dst: dstLabel }));
  }
}

function openMoveModal(it, fullPath) {
  if (!state.lib) return;
  const srcLibId = state.lib.id;
  let dstLibId = srcLibId;
  let dstDir = parentDirOf(fullPath);
  let dirs = [];
  let loading = true;
  let dirReqId = 0;
  let dirAbort = null;

  const loadDirs = async () => {
    const reqId = ++dirReqId;
    if (dirAbort) dirAbort.abort();
    const ac = new AbortController();
    dirAbort = ac;
    loading = true;
    if (state.modalRenderer) state.modalRenderer();
    try {
      const data = await api("/v1/libraries/" + dstLibId + "/fs/list?path=" + encodeURIComponent(dstDir), { signal: ac.signal });
      if (reqId !== dirReqId) return;
      dirs = (data.items || []).filter((x) => x.kind === "dir").sort((a, b) => a.name.localeCompare(b.name));
    } catch (err) {
      if (err?.name === "AbortError" || reqId !== dirReqId) return;
      dirs = [];
      toast(err.message);
    } finally {
      if (reqId === dirReqId) {
        if (dirAbort === ac) dirAbort = null;
        loading = false;
        if (state.modalRenderer) state.modalRenderer();
      }
    }
  };

  showModal(() => t("moveTitle", { name: it.name }), (el) => {
    const lb = document.createElement("label"); lb.textContent = t("moveTargetLib");
    lb.style.display = "block"; lb.style.fontSize = "12px"; lb.style.color = "var(--muted)"; lb.style.marginBottom = "5px";
    const sel = document.createElement("select"); sel.className = "move-select";
    for (const lib of state.libs) {
      const opt = document.createElement("option");
      opt.value = lib.id;
      opt.textContent = lib.name + (lib.id === srcLibId ? " ★" : "");
      opt.selected = lib.id === dstLibId;
      sel.append(opt);
    }
    sel.onchange = () => {
      dstLibId = sel.value;
      dstDir = "";
      void loadDirs();
    };
    el.append(lb, sel);

    const crumbs = document.createElement("div"); crumbs.className = "move-crumbs";
    const curLibObj = state.libs.find((l) => l.id === dstLibId);
    const rootA = document.createElement("a"); rootA.textContent = curLibObj ? curLibObj.name : "/";
    rootA.onclick = () => { dstDir = ""; void loadDirs(); };
    crumbs.append(rootA);
    const segs = dstDir ? dstDir.split("/") : [];
    let acc = "";
    for (const s of segs) {
      acc = acc ? acc + "/" + s : s;
      const target = acc;
      const sep = document.createElement("span"); sep.textContent = "/"; sep.style.color = "var(--outline)";
      const a = document.createElement("a"); a.textContent = s;
      a.onclick = () => { dstDir = target; void loadDirs(); };
      crumbs.append(sep, a);
    }
    el.append(crumbs);

    const list = document.createElement("div"); list.className = "move-list";
    if (loading) {
      const p = document.createElement("div"); p.className = "muted"; p.style.padding = "16px"; p.style.textAlign = "center"; p.textContent = t("moveLoading");
      list.append(p);
    } else if (!dirs.length) {
      const p = document.createElement("div"); p.className = "muted"; p.style.padding = "16px"; p.style.textAlign = "center"; p.textContent = t("moveEmptyDirs");
      list.append(p);
    } else {
      for (const d of dirs) {
        const dPath = dstDir ? dstDir + "/" + d.name : d.name;
        const blocked = srcLibId === dstLibId && it.kind === "dir" && (dPath === fullPath || dPath.startsWith(fullPath + "/"));
        const row = document.createElement("div"); row.className = "move-row" + (blocked ? " disabled" : "");
        const left = document.createElement("div"); left.style.display = "flex"; left.style.alignItems = "center"; left.style.gap = "8px";
        left.append(fileIconChip("dir", d.name), document.createTextNode(d.name));
        row.append(left);
        if (!blocked) {
          row.onclick = () => { dstDir = dPath; void loadDirs(); };
        }
        list.append(row);
      }
    }
    el.append(list);

    const reason = isInvalidMoveTarget(srcLibId, fullPath, it.kind, dstLibId, dstDir);
    const foot = document.createElement("div"); foot.className = "move-foot";
    const hint = document.createElement("span"); hint.className = "muted"; hint.style.fontSize = "12px";
    hint.textContent = reason === "same" ? t("moveSameDir") : reason === "self" ? t("moveInvalidSelf") : "";
    const btnWrap = document.createElement("div"); btnWrap.style.display = "flex"; btnWrap.style.gap = "8px";
    const btnCancel = document.createElement("button"); btnCancel.className = "sm"; btnCancel.textContent = t("modalClose");
    btnCancel.onclick = () => { stopBkPoll(); state.modalRenderer = null; $("modal").close(); };
    const btnOk = document.createElement("button"); btnOk.className = "sm primary"; btnOk.textContent = t("moveHere");
    btnOk.disabled = Boolean(reason) || loading;
    btnOk.onclick = async () => {
      btnOk.disabled = true;
      try {
        await moveEntryTo(srcLibId, fullPath, it.name, dstLibId, dstDir);
        stopBkPoll(); state.modalRenderer = null; $("modal").close();
      } catch (err) {
        toast(err.message);
        btnOk.disabled = false;
      }
    };
    btnWrap.append(btnCancel, btnOk);
    foot.append(hint, btnWrap);
    el.append(foot);
  });

  void loadDirs();
}

function attachDropTarget(el, targetDir) {
  el.ondragover = (e) => {
    if (!draggingEntry || !state.lib) return;
    if (isInvalidMoveTarget(draggingEntry.libId, draggingEntry.path, draggingEntry.kind, state.lib.id, targetDir)) return;
    e.preventDefault();
    e.stopPropagation();
    e.dataTransfer.dropEffect = "move";
    el.classList.add("drop-target");
  };
  el.ondragleave = (e) => {
    if (!el.contains(e.relatedTarget)) el.classList.remove("drop-target");
  };
  el.ondrop = async (e) => {
    if (!draggingEntry || !state.lib) return;
    const src = draggingEntry;
    draggingEntry = null;
    clearDropHighlights();
    if (isInvalidMoveTarget(src.libId, src.path, src.kind, state.lib.id, targetDir)) return;
    e.preventDefault();
    e.stopPropagation();
    try {
      await moveEntryTo(src.libId, src.path, src.name, state.lib.id, targetDir);
    } catch (err) { toast(err.message); }
  };
}

function normNavPath(p) {
  return String(p || "").split("/").filter(Boolean).join("/");
}

function listRequestKey(libId, path, query) {
  return JSON.stringify([libId, path, query || ""]);
}

function dirCacheKey(libId, path) {
  return JSON.stringify([libId, normNavPath(path)]);
}

function getDirCache(libId, path) {
  const k = dirCacheKey(libId, path);
  const hit = state.dirCache.get(k);
  if (!hit) return null;
  if (Date.now() - hit.at > DIR_CACHE_TTL_MS) {
    state.dirCache.delete(k);
    return null;
  }
  state.dirCache.delete(k);
  state.dirCache.set(k, hit);
  return hit;
}

function setDirCache(libId, path, headCommit, items) {
  const k = dirCacheKey(libId, path);
  state.dirCache.delete(k);
  state.dirCache.set(k, {
    libId,
    path: normNavPath(path),
    headCommit: headCommit ?? null,
    items: Array.isArray(items) ? items : [],
    at: Date.now(),
  });
  while (state.dirCache.size > DIR_CACHE_MAX) {
    const oldest = state.dirCache.keys().next().value;
    if (oldest === undefined) break;
    state.dirCache.delete(oldest);
  }
}

function invalidateDirCache(libId) {
  if (!libId) { state.dirCache.clear(); return; }
  for (const [k, v] of state.dirCache) {
    if (v.libId === libId) state.dirCache.delete(k);
  }
}

function clearLoadingTimer() {
  if (state.loadingTimer !== null) {
    clearTimeout(state.loadingTimer);
    state.loadingTimer = null;
  }
  state.loadingOverlay = false;
}

function syncLoadingOverlay() {
  const card = $("workspaceCard");
  const ov = $("workspaceOverlay");
  if (card) card.classList.toggle("is-loading", !!state.loading);
  if (ov) {
    const show = !!state.loading && !!state.loadingOverlay;
    ov.classList.toggle("is-visible", show);
    ov.setAttribute("aria-hidden", show ? "false" : "true");
  }
}

function navigateTo(lib, nextPath) {
  if (!lib) return;
  const targetPath = normNavPath(nextPath);
  const key = listRequestKey(lib.id, targetPath, "");
  // Ignore duplicate clicks while the exact same destination is already loading.
  if (state.loading && state.loadingKey === key) return;
  const libChanged = (state.pendingLibId ?? state.lib?.id) !== lib.id;
  state.pendingLibId = lib.id;
  if (libChanged) renderLibs();
  void refreshFiles({ lib, path: targetPath, query: "", clearSearchOnCommit: true });
}

function renderCrumbs() {
  const el = $("crumbs"); el.innerHTML = "";
  if (!state.lib) { el.textContent = t("selectOrCreateLib"); return; }
  const root = document.createElement("a"); root.textContent = state.lib.name;
  root.onclick = () => navigateTo(state.lib, "");
  attachDropTarget(root, "");
  el.append(root);
  const segs = state.path ? state.path.split("/") : [];
  let acc = "";
  for (const s of segs) {
    acc = acc ? acc + "/" + s : s;
    const sep = document.createElement("span"); sep.textContent = "/"; sep.className = "sep";
    const link = document.createElement("a"); link.textContent = s;
    const target = acc;
    link.onclick = () => navigateTo(state.lib, target);
    attachDropTarget(link, target);
    el.append(sep, link);
  }
}

function renderFiles() {
  syncLoadingOverlay();
  renderCrumbs();
  const tbody = $("fileBody"); tbody.innerHTML = "";
  tbody.classList.toggle("is-loading", !!state.loading);
  const hasLib = !!state.lib;
  const searching = hasLib && !!state.searchQuery;
  $("fileActions").classList.toggle("hidden", !hasLib);
  $("btnClearSearch").classList.toggle("hidden", !searching);
  $("searchBanner").classList.toggle("hidden", !searching);
  $("dropHint").classList.toggle("hidden", !hasLib);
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
  if (state.loading && state.itemsLibId === null && !state.items.length) {
    const tr = document.createElement("tr");
    const td = document.createElement("td"); td.colSpan = 4; td.className = "empty";
    const wrap = document.createElement("span"); wrap.className = "loading-inline";
    const sp = document.createElement("span"); sp.className = "spinner"; sp.setAttribute("aria-hidden", "true");
    wrap.append(sp, document.createTextNode(t("loadingFiles")));
    td.append(wrap); tr.append(td); tbody.append(tr);
    return;
  }
  const basePath = state.itemsLibId === state.lib.id ? state.itemsPath : "";
  const sorted = (state.itemsLibId === null || state.itemsLibId === state.lib.id ? [...state.items] : []).sort((a, b) =>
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
    // Resolve relative entry names against the directory the items were actually fetched from (never a newer state.path).
    const fullPath = it.path || (basePath ? basePath + "/" + it.name : it.name);
    const parentDir = parentDirOf(fullPath);
    const tr = document.createElement("tr");
    tr.draggable = !state.loading;
    tr.ondragstart = (e) => {
      if (state.loading || (e.target && e.target.closest && e.target.closest("button"))) { e.preventDefault(); return; }
      draggingEntry = { libId: state.lib.id, path: fullPath, name: it.name, kind: it.kind };
      if (e.dataTransfer) {
        e.dataTransfer.effectAllowed = "move";
        e.dataTransfer.setData(CC_DRAG_MIME, fullPath);
      }
      tr.classList.add("dragging");
    };
    tr.ondragend = () => {
      draggingEntry = null;
      tr.classList.remove("dragging");
      clearDropHighlights();
    };
    if (it.kind === "dir") attachDropTarget(tr, fullPath);
    const tdName = document.createElement("td");
    const wrap = document.createElement("div"); wrap.className = "name-cell";
    const chip = fileIconChip(it.kind, it.name);
    const label = document.createElement("span");
    label.className = "item-label";
    label.textContent = it.name;
    wrap.append(chip, label);
    if (searching) {
      const sub = document.createElement("span");
      sub.className = "sub-path mono";
      sub.textContent = parentDir ? "/" + parentDir : "/";
      wrap.append(sub);
    }
    wrap.onclick = () => {
      if (state.loading) return;
      if (it.kind === "dir") navigateTo(state.lib, fullPath);
      else previewFile(fullPath, it.name);
    };
    tdName.append(wrap);

    const tdSize = document.createElement("td"); tdSize.className = "meta-cell mono"; tdSize.textContent = it.kind === "dir" ? "—" : fmtBytes(it.size || 0);
    const tdTime = document.createElement("td"); tdTime.className = "meta-cell mono"; tdTime.textContent = fmtTime(it.mtime);
    const tdOps = document.createElement("td");
    const ops = document.createElement("div"); ops.className = "row-actions";

    if (it.kind === "file") {
      const dl = document.createElement("button"); dl.className = "xs dl-btn"; dl.textContent = t("btnDownload");
      dl.onclick = () => { location.href = "/v1/libraries/" + state.lib.id + "/fs/file?download=1&path=" + encodeURIComponent(fullPath); };
      if (state.me?.shares?.enabled) {
        const sh = document.createElement("button"); sh.className = "xs ghost"; sh.textContent = t("btnShare");
        sh.onclick = () => openShareModal(fullPath, it.name);
        ops.append(sh);
      }
      const hi = document.createElement("button"); hi.className = "xs ghost"; hi.textContent = t("btnHistory");
      hi.onclick = () => showFileHistory(fullPath);
      ops.append(dl, hi);
    }
    const mv = document.createElement("button"); mv.className = "xs ghost"; mv.textContent = t("btnMove");
    mv.onclick = () => openMoveModal(it, fullPath);
    const ren = document.createElement("button"); ren.className = "xs ghost"; ren.textContent = t("btnRename");
    ren.onclick = async () => {
      const nextName = prompt(t("promptNewName"), it.name);
      if (!nextName || nextName.trim() === it.name) return;
      const dst = parentDir ? parentDir + "/" + nextName.trim() : nextName.trim();
      try {
        await api("/v1/libraries/" + state.lib.id + "/fs/move", {
          method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ from: fullPath, to: dst }),
        });
        invalidateDirCache(state.lib?.id);
        await refreshFiles({ force: true }); toast(t("toastRenamed"));
      } catch (err) { toast(err.message); }
    };
    const del = document.createElement("button"); del.className = "xs danger"; del.textContent = t("btnDelete");
    del.onclick = async () => {
      if (!confirm(t("confirmDeleteItem", { name: it.name }))) return;
      try {
        await api("/v1/libraries/" + state.lib.id + "/fs/entry?path=" + encodeURIComponent(fullPath), { method: "DELETE" });
        invalidateDirCache(state.lib?.id);
        await refreshFiles({ force: true }); await refreshMe(); toast(t("toastDeleted"));
      } catch (err) { toast(err.message); }
    };
    ops.append(mv, ren, del); tdOps.append(ops);
    tr.append(tdName, tdSize, tdTime, tdOps);
    tbody.append(tr);
  }
}

async function refreshFiles(opts = {}) {
  const reqId = ++state.listReqId;
  if (state.listAbort) { state.listAbort.abort(); state.listAbort = null; }
  const reqLib = "lib" in opts ? opts.lib : state.lib;
  if (!reqLib) {
    clearLoadingTimer();
    state.items = [];
    state.itemsPath = "";
    state.itemsLibId = null;
    state.headCommit = null;
    state.loading = false;
    state.loadingKey = "";
    state.pendingLibId = null;
    renderFiles();
    return;
  }
  const reqLibId = reqLib.id;
  const reqPath = normNavPath("path" in opts ? opts.path : state.path);
  const reqQuery = "query" in opts ? String(opts.query || "") : state.searchQuery;
  const ac = new AbortController();
  state.listAbort = ac;

  // SWR memory cache: when revisiting a cached folder, render immediately and revalidate head silently.
  const cached = !reqQuery && !opts.force ? getDirCache(reqLibId, reqPath) : null;
  if (cached) {
    clearLoadingTimer();
    state.loading = false;
    state.loadingKey = "";
    state.pendingLibId = null;
    state.lib = reqLib;
    state.path = reqPath;
    state.searchQuery = "";
    state.searchTruncated = false;
    if (opts.clearSearchOnCommit) $("searchInput").value = "";
    state.items = cached.items;
    state.itemsPath = cached.path;
    state.itemsLibId = reqLibId;
    state.headCommit = cached.headCommit;
    renderLibs();
    renderFiles();
    try {
      const data = await api(
        "/v1/libraries/" + reqLibId + "/fs/list?path=" + encodeURIComponent(reqPath),
        { signal: ac.signal },
      );
      if (reqId !== state.listReqId) return;
      const nextItems = data.items || [];
      const nextPath = normNavPath(data.path ?? reqPath);
      const nextHead = data.head?.commit ?? null;
      setDirCache(reqLibId, nextPath, nextHead, nextItems);
      const changed =
        nextHead !== cached.headCommit ||
        (nextHead === null && nextItems.length !== cached.items.length);
      if (changed) {
        state.items = nextItems;
        state.itemsPath = nextPath;
        state.itemsLibId = reqLibId;
        state.headCommit = nextHead;
        renderFiles();
      }
    } catch (err) {
      if (err?.name === "AbortError" || reqId !== state.listReqId) return;
      state.dirCache.delete(dirCacheKey(reqLibId, reqPath));
      toast(err.message);
    } finally {
      if (reqId === state.listReqId && state.listAbort === ac) state.listAbort = null;
    }
    return;
  }

  state.loading = true;
  state.loadingKey = listRequestKey(reqLibId, reqPath, reqQuery);
  if (opts.clearItems) {
    state.items = [];
    state.itemsPath = reqPath;
    state.itemsLibId = null;
    state.headCommit = null;
  }
  // Delay showing the translucent overlay so fast folder switches do not flicker.
  // Keep an already-visible overlay steady when retargeting to another destination.
  if (!state.loadingOverlay) {
    if (state.loadingTimer !== null) {
      clearTimeout(state.loadingTimer);
      state.loadingTimer = null;
    }
    state.loadingTimer = setTimeout(() => {
      state.loadingTimer = null;
      if (reqId !== state.listReqId || !state.loading) return;
      state.loadingOverlay = true;
      syncLoadingOverlay();
    }, LOADING_OVERLAY_DELAY_MS);
  }
  if (state.itemsLibId === null && !state.items.length) renderFiles();
  else syncLoadingOverlay();
  try {
    if (reqQuery) {
      const data = await api(
        "/v1/libraries/" + reqLibId + "/fs/search?q=" + encodeURIComponent(reqQuery) + "&path=" + encodeURIComponent(reqPath),
        { signal: ac.signal },
      );
      if (reqId !== state.listReqId) return;
      state.lib = reqLib;
      state.path = reqPath;
      state.searchQuery = reqQuery;
      state.items = data.items || [];
      state.itemsPath = normNavPath(data.path ?? reqPath);
      state.itemsLibId = reqLibId;
      state.headCommit = data.head?.commit ?? null;
      state.searchTruncated = !!data.truncated;
    } else {
      const data = await api(
        "/v1/libraries/" + reqLibId + "/fs/list?path=" + encodeURIComponent(reqPath),
        { signal: ac.signal },
      );
      if (reqId !== state.listReqId) return;
      const nextItems = data.items || [];
      const nextPath = normNavPath(data.path ?? reqPath);
      const nextHead = data.head?.commit ?? null;
      setDirCache(reqLibId, nextPath, nextHead, nextItems);
      state.lib = reqLib;
      state.path = reqPath;
      state.searchQuery = "";
      if (opts.clearSearchOnCommit) $("searchInput").value = "";
      state.items = nextItems;
      state.itemsPath = nextPath;
      state.itemsLibId = reqLibId;
      state.headCommit = nextHead;
      state.searchTruncated = false;
    }
  } catch (err) {
    if (err?.name === "AbortError" || reqId !== state.listReqId) return;
    toast(err.message);
  } finally {
    if (reqId === state.listReqId) {
      if (state.listAbort === ac) state.listAbort = null;
      clearLoadingTimer();
      state.loading = false;
      state.loadingKey = "";
      state.pendingLibId = null;
      renderLibs();
      renderFiles();
    }
  }
}

function runSearch() {
  const q = $("searchInput").value.trim();
  void refreshFiles({ query: q });
}
$("btnSearch").onclick = runSearch;
$("btnClearSearch").onclick = () => { void refreshFiles({ query: "", clearSearchOnCommit: true }); };
$("btnBannerClear").onclick = () => { void refreshFiles({ query: "", clearSearchOnCommit: true }); };
$("searchInput").onkeydown = (e) => {
  if (e.key === "Enter") { e.preventDefault(); runSearch(); }
  else if (e.key === "Escape") { void refreshFiles({ query: "", clearSearchOnCommit: true }); }
};
$("searchInput").onsearch = () => {
  if (!$("searchInput").value.trim() && state.searchQuery) { void refreshFiles({ query: "", clearSearchOnCommit: true }); }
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
  invalidateDirCache(state.lib?.id);
  await refreshFiles({ force: true }); await refreshMe();
  toast(t("toastUploadDone"));
}

$("btnUpload").onclick = () => $("fileInput").click();
$("fileInput").onchange = (e) => { uploadFiles(e.target.files); e.target.value = ""; };
$("btnRefresh").onclick = () => { refreshFiles({ force: true }); refreshMe(); };
$("btnMkdir").onclick = async () => {
  const name = prompt(t("promptNewFolder"));
  if (!name || !name.trim()) return;
  const target = state.path ? state.path + "/" + name.trim() : name.trim();
  try {
    await api("/v1/libraries/" + state.lib.id + "/fs/mkdir", {
      method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ path: target }),
    });
    invalidateDirCache(state.lib?.id);
    await refreshFiles({ force: true }); toast(t("toastFolderCreated"));
  } catch (err) { toast(err.message); }
};

const dz = $("dropzone");
const isInternalDrag = (e) => Boolean(draggingEntry) || Array.from(e.dataTransfer?.types || []).includes(CC_DRAG_MIME);
dz.ondragover = (e) => {
  if (isInternalDrag(e)) return;
  e.preventDefault();
  if (state.lib) dz.classList.add("drag");
};
dz.ondragleave = () => dz.classList.remove("drag");
dz.ondrop = (e) => {
  if (isInternalDrag(e)) return;
  e.preventDefault();
  dz.classList.remove("drag");
  uploadFiles(e.dataTransfer?.files);
};

$("btnLibHistory").onclick = async () => {
  if (!state.lib) return;
  try {
    const libName = state.lib.name;
    const libId = state.lib.id;
    const data = await api("/v1/libraries/" + libId + "/log?limit=50");
    showModal(() => t("snapshotsTitle", { name: libName }), (el) => {
      if (data.commits.length > 1) {
        const bar = document.createElement("div");
        bar.style.display = "flex"; bar.style.justifyContent = "flex-end"; bar.style.marginBottom = "10px";
        const clearBtn = document.createElement("button"); clearBtn.className = "xs danger"; clearBtn.textContent = t("btnClearLibHistory");
        clearBtn.onclick = async () => {
          if (!confirm(t("confirmClearLibHistory", { name: libName }))) return;
          clearBtn.disabled = true;
          try {
            const res = await api("/v1/libraries/" + libId + "/history/clear", { method: "POST" });
            await refreshMe();
            state.modalRenderer = null; $("modal").close();
            toast(t("toastLibHistoryCleared", { commits: res.clearedCommits || 0, freed: fmtBytes(res.freedBytes || 0) }));
          } catch (err) { toast(err.message); clearBtn.disabled = false; }
        };
        bar.append(clearBtn); el.append(bar);
      }
      if (!data.commits.length) { el.textContent = t("noCommits"); return; }
      for (const c of data.commits) {
        const row = document.createElement("div"); row.className = "hist-row";
        const info = document.createElement("div");
        const title = document.createElement("div"); title.style.fontWeight = "500"; title.textContent = c.message || t("noMessage");
        const sub = document.createElement("div"); sub.className = "muted mono"; sub.style.fontSize = "12px";
        sub.textContent = fmtTime(c.time) + " · " + c.device_name + " · #" + c.seq + " (" + c.commit.slice(0, 8) + ")";
        info.append(title, sub);
        const btn = document.createElement("button"); btn.className = "xs soft"; btn.textContent = t("btnRestoreSnapshot");
        btn.onclick = async () => {
          if (!confirm(t("confirmRestore", { seq: c.seq }))) return;
          try {
            await api("/v1/libraries/" + libId + "/restore", {
              method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ commit: c.commit }),
            });
            invalidateDirCache(state.lib?.id);
            state.modalRenderer = null; $("modal").close(); await refreshFiles({ force: true }); toast(t("toastRestored", { seq: c.seq }));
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
        const info = document.createElement("div"); info.className = "mono"; info.style.fontSize = "12.5px";
        info.textContent = fmtTime(v.time) + " · " + (v.sha ? fmtBytes(v.size) : t("statusDeleted")) + " · " + v.device_name;
        const btns = document.createElement("div"); btns.style.display = "flex"; btns.style.gap = "6px";
        if (v.sha) {
          const dl = document.createElement("button"); dl.className = "xs soft"; dl.textContent = t("btnDownloadVersion");
          dl.onclick = () => { location.href = "/v1/libraries/" + libId + "/fs/file?download=1&commit=" + v.commit + "&path=" + encodeURIComponent(fullPath); };
          btns.append(dl);
        }
        row.append(info, btns); el.append(row);
      }
    });
  } catch (err) { toast(err.message); }
}

async function loadApp() {
  const [meData, libsData] = await Promise.all([api("/v1/me"), api("/v1/libraries")]);
  applyMe(meData);
  applyLibs(libsData);
  $("authView").classList.add("hidden");
  $("appView").classList.remove("hidden");
  await refreshFiles();
}

// ---- Shares & Image Host UI ----

let sharePasteHandler = null;
function stopSharePaste() {
  if (sharePasteHandler) {
    document.removeEventListener("paste", sharePasteHandler);
    sharePasteHandler = null;
  }
}

function copyText(text) {
  if (navigator.clipboard && navigator.clipboard.writeText) {
    navigator.clipboard.writeText(text).then(() => toast(t("shCopied"))).catch(() => fallbackCopy(text));
  } else {
    fallbackCopy(text);
  }
}
function fallbackCopy(text) {
  const ta = document.createElement("textarea");
  ta.value = text; ta.style.position = "fixed"; ta.style.opacity = "0";
  document.body.append(ta); ta.select();
  try { document.execCommand("copy"); toast(t("shCopied")); } catch {}
  ta.remove();
}

function shareExpiryText(sh) {
  if (!sh.expires_at) return t("shPermanent");
  if (sh.expires_at <= Date.now()) return t("shExpired");
  return t("shExpiresAt", { time: fmtTime(sh.expires_at) });
}

function buildExpirySelect(defaultVal) {
  const sel = document.createElement("select");
  const opts = [
    ["3600", t("shExp1h")],
    ["86400", t("shExp1d")],
    ["604800", t("shExp7d")],
    ["2592000", t("shExp30d")],
    ["0", t("shExpPerm")],
  ];
  for (const [v, label] of opts) {
    const o = document.createElement("option");
    o.value = v; o.textContent = label;
    if (String(defaultVal) === v) o.selected = true;
    sel.append(o);
  }
  return sel;
}

function renderShareCard(sh, caps, onRevoked) {
  const card = document.createElement("div"); card.className = "bk-card";
  card.style.display = "block";
  const top = document.createElement("div");
  top.style.cssText = "display:flex;align-items:center;justify-content:space-between;gap:8px;flex-wrap:wrap";
  const info = document.createElement("div");
  const title = document.createElement("strong"); title.textContent = sh.filename;
  const meta = document.createElement("div"); meta.className = "bk-meta mono";
  meta.textContent = (sh.path ? "/" + sh.path + " · " : "") + shareExpiryText(sh);
  info.append(title, meta);

  const act = document.createElement("div"); act.className = "bk-actions";
  const btnRevoke = document.createElement("button"); btnRevoke.className = "xs danger"; btnRevoke.textContent = t("shRevoke");
  btnRevoke.onclick = async () => {
    if (!confirm(t("shConfirmRevoke"))) return;
    try {
      await api("/v1/shares/" + sh.id, { method: "DELETE" });
      toast(t("shRevoked"));
      if (onRevoked) onRevoked();
    } catch (err) { toast(err.message); }
  };
  act.append(btnRevoke);
  top.append(info, act);

  let selS = "";
  let selQ = "75";
  const code = document.createElement("code"); code.className = "box";
  const currentUrl = () => {
    if (!sh.variants || !selS) return sh.url;
    return sh.url + "?s=" + selS + "&q=" + selQ;
  };
  const currentMd = () => sh.kind === "image" ? "![" + sh.filename + "](" + currentUrl() + ")" : "[" + sh.filename + "](" + currentUrl() + ")";
  const currentHtml = () => sh.kind === "image" ? '<img src="' + currentUrl() + '" alt="' + sh.filename.replace(/"/g, "&quot;") + '" />' : '<a href="' + currentUrl() + '">' + sh.filename + "</a>";
  code.textContent = currentUrl();

  const btnRow = document.createElement("div"); btnRow.className = "share-controls";
  if (sh.variants) {
    const ls = document.createElement("span"); ls.className = "bk-meta"; ls.textContent = t("shWidth");
    const ss = document.createElement("select");
    const oOrig = document.createElement("option"); oOrig.value = ""; oOrig.textContent = t("shOrig"); ss.append(oOrig);
    for (const s of (caps?.scales || [25, 50, 75, 200])) {
      const o = document.createElement("option"); o.value = String(s); o.textContent = s + "%"; ss.append(o);
    }
    const lq = document.createElement("span"); lq.className = "bk-meta"; lq.textContent = t("shQuality");
    const sq = document.createElement("select"); sq.disabled = true;
    for (const q of (caps?.qualities || [75, 90])) {
      const o = document.createElement("option"); o.value = String(q); o.textContent = String(q); sq.append(o);
    }
    ss.onchange = () => { selS = ss.value; sq.disabled = !selS; code.textContent = currentUrl(); };
    sq.onchange = () => { selQ = sq.value; code.textContent = currentUrl(); };
    btnRow.append(ls, ss, lq, sq);
  }

  const copyBar = document.createElement("div"); copyBar.className = "bk-actions";
  const cUrl = document.createElement("button"); cUrl.className = "xs soft"; cUrl.textContent = t("shCopyUrl");
  cUrl.onclick = () => copyText(currentUrl());
  copyBar.append(cUrl);
  if (sh.kind === "image") {
    const cMd = document.createElement("button"); cMd.className = "xs soft"; cMd.textContent = t("shCopyMd");
    cMd.onclick = () => copyText(currentMd());
    const cHtml = document.createElement("button"); cHtml.className = "xs ghost"; cHtml.textContent = t("shCopyHtml");
    cHtml.onclick = () => copyText(currentHtml());
    copyBar.append(cMd, cHtml);
  }
  card.append(top, code);
  if (sh.variants) card.append(btnRow);
  card.append(copyBar);
  return card;
}

function openShareModal(fullPath, name) {
  let data = null;
  let expVal = "0";
  let forceDl = false;

  const load = async () => {
    try {
      data = await api("/v1/shares?library_id=" + encodeURIComponent(state.lib.id) + "&path=" + encodeURIComponent(fullPath));
      if (state.modalRenderer) state.modalRenderer();
    } catch (err) { toast(err.message); }
  };

  showModal(() => t("shModalTitle", { name }), (body) => {
    const caps = data?.capabilities || state.me?.shares;
    if (caps && !caps.enabled) {
      const warn = document.createElement("div"); warn.className = "share-warn"; warn.textContent = t("shDisabledWarn");
      body.append(warn);
      return;
    }
    if (caps) {
      const note = document.createElement("div"); note.className = "share-note";
      note.textContent = caps.images_binding ? t("shImagesBindingOn") : t("shNoImagesBinding");
      body.append(note);
    }

    const row = document.createElement("div"); row.className = "share-controls";
    const lbl = document.createElement("span"); lbl.className = "bk-meta"; lbl.textContent = t("shExpiryLabel");
    const sel = buildExpirySelect(expVal);
    sel.onchange = () => { expVal = sel.value; };
    const chkWrap = document.createElement("label"); chkWrap.className = "bk-check";
    const chk = document.createElement("input"); chk.type = "checkbox"; chk.checked = forceDl;
    chk.onchange = () => { forceDl = chk.checked; };
    chkWrap.append(chk, document.createTextNode(t("shForceDownload")));
    const btnCreate = document.createElement("button"); btnCreate.className = "primary sm"; btnCreate.textContent = t("shCreateLink");
    btnCreate.onclick = async () => {
      try {
        await api("/v1/shares", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({
            library_id: state.lib.id,
            path: fullPath,
            expires_in_seconds: Number(expVal) || null,
            download: forceDl,
          }),
        });
        toast(t("shLinkCreated"));
        await load();
      } catch (err) { toast(err.message); }
    };
    row.append(lbl, sel, chkWrap, btnCreate);
    body.append(row);

    const sec = document.createElement("div"); sec.className = "bk-section";
    if (!data) {
      const p = document.createElement("p"); p.className = "muted"; p.textContent = "...";
      sec.append(p);
    } else if (!data.shares.length) {
      const p = document.createElement("p"); p.className = "muted"; p.textContent = t("shNoLinks");
      sec.append(p);
    } else {
      for (const sh of data.shares) sec.append(renderShareCard(sh, caps, load));
    }
    body.append(sec);
  });

  load();
}

function openSharesHubModal() {
  let tab = "links";
  let sharesData = null;
  let tokensData = null;
  let lastCreatedToken = null;
  let lastUploaded = null;
  let uploadLibId = state.lib?.id || state.libs[0]?.id || "";
  let uploadPrefix = "";
  let uploadExp = "0";
  let tokName = "PicGo";
  let tokLibId = state.lib?.id || state.libs[0]?.id || "";
  let tokPrefix = "";
  let tokExp = "0";
  let uploading = false;

  const loadAll = async () => {
    try {
      const [s, tk] = await Promise.all([api("/v1/shares"), api("/v1/image-tokens")]);
      sharesData = s; tokensData = tk;
      if (state.modalRenderer) state.modalRenderer();
    } catch (err) { toast(err.message); }
  };

  const doUploadFile = async (file) => {
    if (!file) { toast(t("shPickImageFirst")); return; }
    if (!uploadLibId) { toast(t("shNoLibs")); return; }
    uploading = true;
    if (state.modalRenderer) state.modalRenderer();
    try {
      const fd = new FormData();
      fd.append("file", file, file.name || "paste.png");
      fd.append("library_id", uploadLibId);
      if (uploadPrefix.trim()) fd.append("prefix", uploadPrefix.trim());
      if (Number(uploadExp) > 0) fd.append("expires_in_seconds", uploadExp);
      const res = await fetch("/v1/images/upload", { method: "POST", body: fd, credentials: "same-origin" });
      const payload = await res.json().catch(() => ({}));
      if (!res.ok) throw new Error(payload?.error?.message || ("HTTP " + res.status));
      lastUploaded = payload.share;
      toast(t("shUploadDone"));
      await loadAll();
      invalidateDirCache(uploadLibId);
      if (state.lib && state.lib.id === uploadLibId) await refreshFiles({ force: true });
    } catch (err) {
      toast(err.message);
    } finally {
      uploading = false;
      if (state.modalRenderer) state.modalRenderer();
    }
  };

  stopSharePaste();
  sharePasteHandler = (e) => {
    if (!$("modal").open || tab !== "images") return;
    const caps = sharesData?.capabilities || state.me?.shares;
    if (!caps?.enabled) return;
    const items = e.clipboardData?.items || [];
    for (const it of items) {
      if (it.type && it.type.startsWith("image/")) {
        const f = it.getAsFile();
        if (f) { e.preventDefault(); doUploadFile(f); break; }
      }
    }
  };
  document.addEventListener("paste", sharePasteHandler);

  showModal(() => t("shHubTitle"), (body) => {
    const caps = sharesData?.capabilities || state.me?.shares;
    if (caps && !caps.enabled) {
      const warn = document.createElement("div"); warn.className = "share-warn"; warn.textContent = t("shDisabledWarn");
      body.append(warn);
    }

    const tabs = document.createElement("div"); tabs.className = "tabs"; tabs.style.marginBottom = "12px";
    const tLinks = document.createElement("button"); tLinks.type = "button"; tLinks.textContent = t("shTabLinks");
    tLinks.className = tab === "links" ? "active" : "";
    tLinks.onclick = () => { tab = "links"; if (state.modalRenderer) state.modalRenderer(); };
    const tImages = document.createElement("button"); tImages.type = "button"; tImages.textContent = t("shTabImages");
    tImages.className = tab === "images" ? "active" : "";
    tImages.onclick = () => { tab = "images"; if (state.modalRenderer) state.modalRenderer(); };
    tabs.append(tLinks, tImages);
    body.append(tabs);

    if (tab === "links") {
      if (!sharesData) {
        const p = document.createElement("p"); p.className = "muted"; p.textContent = "...";
        body.append(p);
      } else if (!sharesData.shares.length) {
        const p = document.createElement("p"); p.className = "muted"; p.textContent = t("shNoLinks");
        body.append(p);
      } else {
        for (const sh of sharesData.shares) body.append(renderShareCard(sh, caps, loadAll));
      }
      return;
    }

    // Tab: Image Host & API
    if (caps) {
      const note = document.createElement("div"); note.className = "share-note";
      note.textContent = caps.images_binding ? t("shImagesBindingOn") : t("shNoImagesBinding");
      body.append(note);
    }

    const upSec = document.createElement("div");
    const upH = document.createElement("h4"); upH.style.margin = "4px 0 8px"; upH.textContent = t("shUploadTitle");
    upSec.append(upH);

    if (!state.libs.length) {
      const p = document.createElement("p"); p.className = "muted"; p.textContent = t("shNoLibs");
      upSec.append(p);
    } else if (caps?.enabled) {
      const form = document.createElement("div"); form.className = "bk-form";
      const fLib = document.createElement("div");
      const lLib = document.createElement("label"); lLib.textContent = t("shTargetLib");
      const sLib = document.createElement("select");
      for (const l of state.libs) {
        const o = document.createElement("option"); o.value = l.id; o.textContent = l.name;
        if (l.id === uploadLibId) o.selected = true;
        sLib.append(o);
      }
      sLib.onchange = () => { uploadLibId = sLib.value; };
      fLib.append(lLib, sLib);

      const fPre = document.createElement("div");
      const lPre = document.createElement("label"); lPre.textContent = t("shPrefix");
      const iPre = document.createElement("input"); iPre.placeholder = "images/"; iPre.value = uploadPrefix;
      iPre.oninput = () => { uploadPrefix = iPre.value; };
      fPre.append(lPre, iPre);

      const fExp = document.createElement("div");
      const lExp = document.createElement("label"); lExp.textContent = t("shExpiryLabel");
      const sExp = buildExpirySelect(uploadExp);
      sExp.onchange = () => { uploadExp = sExp.value; };
      fExp.append(lExp, sExp);

      const fFile = document.createElement("div");
      const lFile = document.createElement("label"); lFile.textContent = t("shUploadBtn");
      const iFile = document.createElement("input"); iFile.type = "file"; iFile.accept = "image/*";
      fFile.append(lFile, iFile);

      form.append(fLib, fPre, fExp, fFile);
      upSec.append(form);

      const upAct = document.createElement("div"); upAct.className = "share-controls";
      const btnUp = document.createElement("button"); btnUp.className = "primary sm"; btnUp.disabled = uploading;
      btnUp.textContent = uploading ? t("shUploading") : t("shUploadBtn");
      btnUp.onclick = () => doUploadFile(iFile.files && iFile.files[0]);
      const hint = document.createElement("span"); hint.className = "bk-meta"; hint.textContent = t("shPasteHint");
      upAct.append(btnUp, hint);
      upSec.append(upAct);
    }
    if (lastUploaded) {
      upSec.append(renderShareCard(lastUploaded, caps, () => { lastUploaded = null; loadAll(); }));
    }
    body.append(upSec);

    // Tokens & PicGo section
    const tokSec = document.createElement("div"); tokSec.className = "bk-section";
    const tokH = document.createElement("h4"); tokH.textContent = t("shTokensTitle");
    tokSec.append(tokH);

    if (lastCreatedToken) {
      const box = document.createElement("div"); box.className = "job-box";
      const w = document.createElement("div"); w.className = "bk-meta"; w.textContent = t("shTokenOnceWarn");
      const tc = document.createElement("code"); tc.className = "box"; tc.textContent = lastCreatedToken;
      const cTok = document.createElement("button"); cTok.className = "xs soft"; cTok.textContent = t("shCopyToken");
      cTok.onclick = () => copyText(lastCreatedToken);
      box.append(w, tc, cTok);
      tokSec.append(box);
    }

    if (state.libs.length && caps?.enabled) {
      const tf = document.createElement("div"); tf.className = "bk-form";
      const fn = document.createElement("div");
      const ln = document.createElement("label"); ln.textContent = t("shTokenName");
      const iname = document.createElement("input"); iname.value = tokName;
      iname.oninput = () => { tokName = iname.value; };
      fn.append(ln, iname);

      const fl = document.createElement("div");
      const ll = document.createElement("label"); ll.textContent = t("shTargetLib");
      const sl = document.createElement("select");
      for (const l of state.libs) {
        const o = document.createElement("option"); o.value = l.id; o.textContent = l.name;
        if (l.id === tokLibId) o.selected = true;
        sl.append(o);
      }
      sl.onchange = () => { tokLibId = sl.value; };
      fl.append(ll, sl);

      const fp = document.createElement("div");
      const lp = document.createElement("label"); lp.textContent = t("shPrefix");
      const ip = document.createElement("input"); ip.placeholder = "images/"; ip.value = tokPrefix;
      ip.oninput = () => { tokPrefix = ip.value; };
      fp.append(lp, ip);

      const fe = document.createElement("div");
      const le = document.createElement("label"); le.textContent = t("shExpiryLabel");
      const se = buildExpirySelect(tokExp);
      se.onchange = () => { tokExp = se.value; };
      fe.append(le, se);

      tf.append(fn, fl, fp, fe);
      tokSec.append(tf);

      const tact = document.createElement("div"); tact.className = "share-controls";
      const btnTok = document.createElement("button"); btnTok.className = "primary sm"; btnTok.textContent = t("shCreateToken");
      btnTok.onclick = async () => {
        try {
          const res = await api("/v1/image-tokens", {
            method: "POST",
            headers: { "Content-Type": "application/json" },
            body: JSON.stringify({
              name: tokName.trim() || "PicGo",
              library_id: tokLibId,
              prefix: tokPrefix.trim(),
              expires_in_seconds: Number(tokExp) || null,
            }),
          });
          lastCreatedToken = res.token;
          await loadAll();
        } catch (err) { toast(err.message); }
      };
      tact.append(btnTok);
      tokSec.append(tact);
    }

    const tokList = tokensData?.tokens || [];
    if (!tokensData) {
      const p = document.createElement("p"); p.className = "muted"; p.textContent = "...";
      tokSec.append(p);
    } else if (!tokList.length) {
      const p = document.createElement("p"); p.className = "muted"; p.textContent = t("shNoTokens");
      tokSec.append(p);
    } else {
      for (const tk of tokList) {
        const card = document.createElement("div"); card.className = "bk-card";
        const info = document.createElement("div");
        const nm = document.createElement("strong"); nm.textContent = tk.name;
        const meta = document.createElement("div"); meta.className = "bk-meta mono";
        const libName = state.libs.find((l) => l.id === tk.library_id)?.name || tk.library_id;
        meta.textContent = libName + (tk.prefix ? "/" + tk.prefix : "") + " · " + shareExpiryText(tk) + " · " + (tk.last_used_at ? t("shLastUsed", { time: fmtTime(tk.last_used_at) }) : t("shNeverUsed"));
        info.append(nm, meta);
        const del = document.createElement("button"); del.className = "xs danger"; del.textContent = t("shRevoke");
        del.onclick = async () => {
          if (!confirm(t("shConfirmRevokeToken", { name: tk.name }))) return;
          try {
            await api("/v1/image-tokens/" + tk.id, { method: "DELETE" });
            toast(t("shTokenRevoked"));
            await loadAll();
          } catch (err) { toast(err.message); }
        };
        card.append(info, del);
        tokSec.append(card);
      }
    }

    // PicGo config snippet
    const picH = document.createElement("h4"); picH.style.margin = "14px 0 4px"; picH.textContent = t("shPicgoTitle");
    const picCfg = JSON.stringify({
      url: location.origin + "/v1/images/upload",
      paramName: "file",
      jsonPath: "url",
      customHeader: JSON.stringify({ Authorization: "Bearer " + (lastCreatedToken || "<YOUR_CC_IMG_TOKEN>") }),
    }, null, 2);
    const picPre = document.createElement("pre"); picPre.className = "picgo-box"; picPre.textContent = picCfg;
    const btnCopyPicgo = document.createElement("button"); btnCopyPicgo.className = "xs soft"; btnCopyPicgo.textContent = t("shCopyPicgo");
    btnCopyPicgo.onclick = () => copyText(picCfg);
    tokSec.append(picH, picPre, btnCopyPicgo);
    body.append(tokSec);
  });

  loadAll();
}

$("btnShares").onclick = () => openSharesHubModal();

(async function init() {
  if (readSavedLang()) persistLang(state.lang);
  applyI18n();
  const statusP = api("/v1/status").catch(() => null).then((s) => {
    state.status = s;
    if (state.status?.bootstrap) {
      $("authHint").textContent = t("authHintBootstrap");
      setAuthMode("register");
    } else if (state.status?.signup === "closed") {
      $("authTabs").classList.add("hidden");
    }
  });
  try {
    await loadApp();
  } catch {
    await statusP;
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
