// Lightweight i18n helpers for CloudCove Server (Web UI & API error localization).
// Default fallback is English ("en") whenever browser/request language does not match.

export type Lang = "en" | "zh";

export const LANG_COOKIE = "cloudcove_lang";

/** Match a single BCP-47 / POSIX language tag to a supported language, or null. */
export function matchLangTag(tag: string | null | undefined): Lang | null {
  if (!tag) return null;
  const norm = tag.trim().toLowerCase().replace(/_/g, "-");
  if (!norm || norm === "*") return null;
  const primary = norm.split("-")[0];
  if (primary === "zh") return "zh";
  if (primary === "en") return "en";
  return null;
}

/** Parse the `cloudcove_lang` cookie value from a Cookie header, if valid. */
export function readLangCookie(cookieHeader: string | null): Lang | null {
  if (!cookieHeader) return null;
  for (const part of cookieHeader.split(";")) {
    const idx = part.indexOf("=");
    if (idx < 0) continue;
    const k = part.slice(0, idx).trim();
    if (k !== LANG_COOKIE) continue;
    const v = part.slice(idx + 1).trim();
    if (v === "en" || v === "zh") return v;
  }
  return null;
}

/** Parse HTTP `Accept-Language` header respecting q-weights; falls back to `"en"`. */
export function parseAcceptLanguage(header: string | null): Lang {
  if (!header) return "en";
  const entries = header
    .split(",")
    .map((raw, idx) => {
      const parts = raw.trim().split(";");
      const tag = parts[0]?.trim() ?? "";
      let q = 1;
      for (let i = 1; i < parts.length; i++) {
        const kv = parts[i].trim().split("=");
        if (kv[0]?.trim().toLowerCase() === "q") {
          const parsed = Number(kv[1]);
          q = Number.isFinite(parsed) ? parsed : 0;
        }
      }
      return { tag, q, idx };
    })
    .filter((e) => e.tag && e.q > 0)
    .sort((a, b) => b.q - a.q || a.idx - b.idx);

  for (const entry of entries) {
    const matched = matchLangTag(entry.tag);
    if (matched) return matched;
  }
  return "en";
}

/** Resolve effective language for an incoming HTTP request: Cookie > Accept-Language > "en". */
export function detectRequestLang(req: Request): Lang {
  return readLangCookie(req.headers.get("Cookie")) ?? parseAcceptLanguage(req.headers.get("Accept-Language"));
}

// ponytail: Centralized server API error translation table so Durable Objects
// keep a single wire format while HTTP responses adapt to request language.
const ERROR_ZH_TO_EN: Record<string, string> = {
  "服务器内部错误": "Internal server error",
  "请求过于频繁，请稍后再试": "Too many requests, please try again later",
  "请求过于频繁，请一分钟后再试": "Too many requests, please try again in a minute",
  "用户不存在": "User not found",
  "请求体不是有效的 JSON": "Request body is not valid JSON",
  "仅管理员可创建用户": "Only administrators can create users",
  "expect 和 commit 必须为合法的 SHA-256": "expect and commit must be valid SHA-256 hashes",
  "单次提交不能超过 32 MB": "Commit payload cannot exceed 32 MB",
  "提交二进制帧格式错误": "Invalid commit binary framing",
  "from / to 参数不合法": "Invalid from / to parameters",
  "path 不合法": "Invalid path",
  "commit 必须为合法的 SHA-256": "commit must be a valid SHA-256 hash",
  "该端点仅接受 WebSocket 升级请求": "This endpoint only accepts WebSocket upgrade requests",
  "路径不合法": "Invalid path",
  "提交版本不存在": "Commit not found",
  "路径不存在": "Path not found",
  "路径不存在或不是目录": "Path not found or is not a directory",
  "搜索关键词不能为空": "Search query cannot be empty",
  "搜索关键词过长": "Search query is too long",
  "目标不是目录": "Target is not a directory",
  "文件路径不合法": "Invalid file path",
  "文件不存在": "File not found",
  "目标是目录，不能按文件下载": "Target is a directory and cannot be downloaded as a file",
  "chunks 必须为合法的 SHA-256": "chunks must be a valid SHA-256 hash",
  "分块清单不存在，请重新上传": "Chunk manifest not found, please upload again",
  "文件超过允许的最大体积": "File exceeds the maximum allowed size",
  "目录路径不合法": "Invalid directory path",
  "源路径或目标路径不合法": "Invalid source or destination path",
  "单个对象最大 32 MB": "Single object cannot exceed 32 MB",
  "对象内容与 SHA-256 或结构校验不匹配": "Object content does not match SHA-256 or structure check",
  "上传流量超过限制": "Upload bandwidth limit exceeded",
  "上传流量超过每小时限制，请稍后重试": "Hourly upload bandwidth limit exceeded, please try again later",
  "存储空间已满": "Storage quota exceeded",
  "元数据对象最大 4 MB": "Metadata object cannot exceed 4 MB",
  "对象 ID 不合法": "Invalid object ID",
  "对象不存在": "Object not found",
  "批量上传最大 32 MB": "Batch upload cannot exceed 32 MB",
  "批量帧格式错误": "Invalid batch binary framing",
  "用户名需为 2-32 位字母、数字、点、下划线或短横线，且以字母或数字开头":
    "Username must be 2–32 chars (letters, digits, ., _, -) starting with a letter or digit",
  "密码长度需在 6-128 个字符之间": "Password must be 6–128 characters long",
  "当前服务器已关闭公开注册": "Public registration is disabled on this server",
  "该用户名已被注册": "Username is already taken",
  "请输入用户名和密码": "Please enter username and password",
  "用户名或密码错误": "Invalid username or password",
  "新密码长度需在 6-128 个字符之间": "New password must be 6–128 characters long",
  "原密码错误": "Current password is incorrect",
  "登录状态已失效，请重新登录": "Session expired, please sign in again",
  "请先登录": "Please sign in first",
  "资料库不存在": "Library not found",
  "资料库名称不合法（不能为空，不能包含 / \\ 等非法字符）":
    "Invalid library name (cannot be empty or contain / \\ or illegal characters)",
  "资料库名称不合法": "Invalid library name",
  "已存在同名资料库": "A library with this name already exists",
  "并发写入冲突，请稍后重试": "Concurrent write conflict, please retry",
  "文件内容缺失": "File content is missing",
  "无权访问该资料库": "No permission to access this library",
  "远端已有新提交，请先同步": "Remote has newer commits, please sync first",
  "提交过于频繁，请稍后重试": "Too many commits, please try again later",
  "该提交不在此资料库的历史记录中": "Commit is not in this library's history",
  "基础提交不存在": "Base commit not found",
  "路径不能为空": "Path cannot be empty",
  "父目录不存在": "Parent directory not found",
  "父路径不是目录": "Parent path is not a directory",
  "目标不存在": "Target does not exist",
  "目标路径已存在": "Destination path already exists",
  "目标路径是目录，无法覆盖为文件": "Destination is a directory and cannot be overwritten by a file",
  "目标已存在且禁止覆盖": "Destination already exists and overwrite is disabled",
  "无效的文件路径": "Invalid file path",
  "源路径和目标路径不能为空": "Source and destination paths cannot be empty",
  "源路径不存在": "Source path not found",
  "不能将目录移动或复制到自身子目录": "Cannot move or copy a directory into itself",
  "源路径与目标路径相同": "Source and destination paths are identical",
  "无效的目标路径": "Invalid destination path",
  "提交对象不存在": "Commit object not found",
  "提交的父节点与当前 head 不匹配": "Commit parent does not match current head",
  "父提交不存在": "Parent commit not found",
  "缺少目录树对象": "Missing tree object",
  "目标历史版本不存在": "Target snapshot not found",
  "DO Blobs 存储模式下不支持外链分享与图床功能，请先切换到 R2 或外部 S3 存储":
    "Share links and image hosting are not supported on DO Blobs storage; switch to R2 or external S3 first",
  "目录前缀不合法": "Invalid folder prefix",
  "有效期参数不合法": "Invalid expiration parameter",
  "不支持的图片宽度参数，允许值: 480, 960, 1440, 1920":
    "Unsupported image width; allowed values: 480, 960, 1440, 1920",
  "不支持的图片质量参数，允许值: 75, 90":
    "Unsupported image quality; allowed values: 75, 90",
  "请指定资料库": "Please specify a library",
  "暂不支持直接分享目录": "Sharing directories directly is not supported",
  "分享链接不存在": "Share link not found",
  "令牌名称过长": "Token name is too long",
  "请指定目标资料库": "Please specify a target library",
  "上传令牌不存在": "Upload token not found",
  "上传令牌无效或已过期": "Upload token is invalid or expired",
  "无法解析上传表单": "Failed to parse upload form",
  "未找到上传的图片文件": "No image file found in upload",
  "图片文件不能为空": "Image file cannot be empty",
  "单张图片不能超过 32 MB": "Single image cannot exceed 32 MB",
  "仅支持上传图片格式（png/jpg/jpeg/gif/webp/avif/bmp/ico/svg）":
    "Only image formats are supported (png/jpg/jpeg/gif/webp/avif/bmp/ico/svg)",
  "目标文件路径不合法": "Invalid target file path",
};

export function localizeErrorMessage(message: string, lang: Lang): string {
  if (lang === "zh") return message;
  const exact = ERROR_ZH_TO_EN[message];
  if (exact) return exact;

  let m = message.match(/^未知路由 (.+)$/);
  if (m) return `Unknown route ${m[1]}`;
  m = message.match(/^未知资料库路由 (.+)$/);
  if (m) return `Unknown library route ${m[1]}`;
  m = message.match(/^shas 必须是最多 (\d+) 个合法 SHA-256 的数组$/);
  if (m) return `shas must be an array of at most ${m[1]} valid SHA-256 hashes`;
  m = message.match(/^请提供合法对象 SHA-256 及 (.+) 头$/);
  if (m) return `Please provide a valid object SHA-256 and ${m[1]} header`;
  m = message.match(/^单次最多上传 (\d+) 个对象$/);
  if (m) return `At most ${m[1]} objects per upload`;
  m = message.match(/^对象 (.+) 校验失败$/);
  if (m) return `Object ${m[1]} verification failed`;
  m = message.match(/^缺少 (\d+) 个对象$/);
  if (m) return `Missing ${m[1]} objects`;

  return message;
}
