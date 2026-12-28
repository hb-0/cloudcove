# Stage 1: Bundle TypeScript server into a single ESM module
FROM node:22-slim AS build
WORKDIR /src
COPY package.json package-lock.json ./
RUN npm ci
COPY tsconfig.json wrangler.jsonc ./
COPY shared ./shared
COPY src ./src
RUN npx wrangler deploy --dry-run --outdir dist

# Stage 2: Official distroless Cloudflare workerd runtime
# Official ENTRYPOINT is: /usr/local/bin/workerd serve /app --socket-addr=http=*:8787
FROM docker.io/cloudflare/workerd:latest
COPY --from=build /src/dist/index.js /app/index.js
COPY wrangler.workerd.jsonc /app/wrangler.jsonc
CMD ["--experimental", "--data-dir=/data"]
