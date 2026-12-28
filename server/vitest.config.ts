import { cloudflareTest, readD1Migrations } from "@cloudflare/vitest-pool-workers";
import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    testTimeout: 60_000,
    projects: [
      {
        plugins: [
          cloudflareTest(async () => ({
            wrangler: { configPath: "./wrangler.jsonc" },
            miniflare: { bindings: { TEST_MIGRATIONS: await readD1Migrations("./migrations") } },
          })),
        ],
        test: {
          name: "r2",
          include: ["test/**/*.test.ts"],
          exclude: ["test/do-blobs.test.ts", "test/s3.test.ts"],
          setupFiles: ["./test/setup.ts"],
          testTimeout: 60_000,
        },
      },
      {
        plugins: [
          cloudflareTest(async () => ({
            wrangler: { configPath: "./wrangler.do.jsonc" },
            miniflare: { bindings: { TEST_MIGRATIONS: await readD1Migrations("./migrations") } },
          })),
        ],
        test: {
          name: "do-blobs",
          include: ["test/do-blobs.test.ts"],
          setupFiles: ["./test/setup.ts"],
          testTimeout: 60_000,
        },
      },
      {
        plugins: [
          cloudflareTest(async () => ({
            wrangler: { configPath: "./wrangler.s3.jsonc" },
            miniflare: {
              bindings: {
                TEST_MIGRATIONS: await readD1Migrations("./migrations"),
                S3_ENDPOINT: "https://s3.example.test",
                S3_BUCKET: "cloudcove-test",
                S3_PREFIX: "cloudcove/",
                S3_REGION: "us-west-004",
                S3_ACCESS_KEY_ID: "test-ak",
                S3_SECRET_ACCESS_KEY: "test-sk",
              },
            },
          })),
        ],
        test: {
          name: "s3",
          include: ["test/s3.test.ts"],
          setupFiles: ["./test/setup.ts"],
          testTimeout: 60_000,
        },
      },
    ],
  },
});
