import type { Account } from "./account";
import type { Blobs } from "./blobs";
import type { Library } from "./library";
import type { Limiter } from "./limiter";

export interface Env {
  DB: D1Database;
  /** Primary blob storage (R2). Key format: `u/<user_id>/o/<sha>`. */
  OBJECTS: R2Bucket;
  /** Optional Durable Object blob fallback when R2 and S3 are not configured; `withObjects` adapts it onto `OBJECTS`. */
  BLOBS?: DurableObjectNamespace<Blobs>;
  /** Optional S3-compatible object storage (Backblaze B2, Oracle OCI, MinIO, AWS S3, etc.) used when R2 is not bound. */
  S3_ENDPOINT?: string;
  S3_BUCKET?: string;
  /** Required S3 object key prefix (defaults to `cloudcove/`). */
  S3_PREFIX?: string;
  S3_ACCESS_KEY_ID?: string;
  S3_SECRET_ACCESS_KEY?: string;
  /** S3 signing region (defaults to `auto`). */
  S3_REGION?: string;
  /** Use path-style URLs (`endpoint/bucket/key`); defaults to `true`. Set `false` for virtual-hosted-style. */
  S3_FORCE_PATH_STYLE?: string;
  ACCOUNT: DurableObjectNamespace<Account>;
  LIBRARY: DurableObjectNamespace<Library>;
  LIMITER: DurableObjectNamespace<Limiter>;
  /** Optional Cloudflare Images binding for on-demand public image resizing/quality variants. */
  IMAGES?: ImagesBinding;
  /** Defaults to `closed` (single-owner: only the first account can self-register); set `open` to allow public sign-up. */
  SIGNUP?: string;
  /** Default per-user storage quota in bytes. */
  DEFAULT_QUOTA_BYTES?: string;
  /** Optional DO location hint (`apac`, `weur`, `enam`, etc.). */
  LOCATION_HINT?: string;
  /** Optional comma-separated CORS origins for API access. */
  ALLOWED_ORIGINS?: string;
}
