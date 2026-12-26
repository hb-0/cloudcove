import type { Account } from "./account";
import type { Blobs } from "./blobs";
import type { Library } from "./library";
import type { Limiter } from "./limiter";

export interface Env {
  DB: D1Database;
  /** Primary blob storage (R2). Key format: `u/<user_id>/o/<sha>`. */
  OBJECTS: R2Bucket;
  /** Optional Durable Object blob fallback when R2 is not bound; `withObjects` adapts it onto `OBJECTS`. */
  BLOBS?: DurableObjectNamespace<Blobs>;
  ACCOUNT: DurableObjectNamespace<Account>;
  LIBRARY: DurableObjectNamespace<Library>;
  LIMITER: DurableObjectNamespace<Limiter>;
  /** Defaults to `closed` (single-owner: only the first account can self-register); set `open` to allow public sign-up. */
  SIGNUP?: string;
  /** Default per-user storage quota in bytes. */
  DEFAULT_QUOTA_BYTES?: string;
  /** Optional DO location hint (`apac`, `weur`, `enam`, etc.). */
  LOCATION_HINT?: string;
  /** Optional comma-separated CORS origins for API access. */
  ALLOWED_ORIGINS?: string;
}
