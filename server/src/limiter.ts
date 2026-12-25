// Per-IP rate limiter Durable Object (for login, register and WebDAV auth abuse protection).
// Automatically cleans itself up via alarm after 2 minutes of inactivity.

import { DurableObject } from "cloudflare:workers";
import type { Env } from "./env";
import { fail, P, sha256hex } from "./http";

export class Limiter extends DurableObject<Env> {
  async take(capacity: number, periodMs: number): Promise<boolean> {
    const t = Date.now();
    const b = (await this.ctx.storage.get<[number, number]>("b")) ?? [capacity, t];
    const tokens = Math.min(capacity, b[0] + ((t - b[1]) / periodMs) * capacity);
    const ok = tokens >= 1;
    await this.ctx.storage.put("b", [ok ? tokens - 1 : tokens, t]);
    await this.ctx.storage.setAlarm(t + 2 * periodMs);
    return ok;
  }

  async alarm() {
    await this.ctx.storage.deleteAll();
  }
}

export const clientIp = (req: Request): string | null => req.headers.get("CF-Connecting-IP");

export const ipHash = async (ip: string) => (await sha256hex(`cloudcove-ip:${ip}`)).slice(0, 32);

export async function limitAuth(env: Env, ip: string | null, scope = "auth"): Promise<void> {
  if (!ip) return;
  const name = `${scope}:${await ipHash(ip)}`;
  const ok = await env.LIMITER.get(env.LIMITER.idFromName(name)).take(P.auth_per_ip_per_minute, 60_000);
  if (!ok) fail("rate_limited", "请求过于频繁，请一分钟后再试", { retry_after: 60 });
}
