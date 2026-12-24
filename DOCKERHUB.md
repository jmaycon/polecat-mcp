<!-- Short description, at most 100 characters:
Polite, token-efficient website reading for AI agents over MCP, with Crawl4AI as the browser
Everything below this comment is the overview. -->
# polecat-mcp

**Lets AI agents read websites, without flooding their context or annoying the sites.**

polecat-mcp is a small [MCP](https://modelcontextprotocol.io) server, written in Rust. It returns the few lines of a page that answer a
question. Most pages need only a quick plain request; for those that need a browser it uses
[Crawl4AI](https://github.com/unclecode/crawl4ai).

| Tool | What it does |
|---|---|
| `page` | Reads one page and returns only the sections that match a question, or an outline |
| `site` | Reads a small part of one site and returns one line per page, best match first |

- **Polite:** follows robots.txt, spaces its requests and backs off when a site pushes back. No stealth, no proxies.
- **Closed by default:** callers need a token, and limits are built in.
- **Lean:** no shell and no package manager inside; it runs as an ordinary user.

## Tags

`latest` is the newest version. Versions such as `0.1.0` are never replaced. Images are for `linux/amd64`.

## Quick start

Save this as `compose.yml`:

```yaml
# polecat-mcp with its own Crawl4AI. Secrets and changes go into .env next to this file.
services:
  polecat:
    image: jmaycon/polecat-mcp:${POLECAT_VERSION:-latest}
    restart: unless-stopped
    ports: ["${POLECAT_BIND:-127.0.0.1}:${POLECAT_PORT:-8738}:8738"]
    environment:
      POLECAT_TOKEN: ${POLECAT_TOKEN:?set it in .env}
      POLECAT_CRAWL4AI: http://crawl4ai:11235
      POLECAT_CRAWL4AI_TOKEN: ${CRAWL4AI_API_TOKEN:?set it in .env}
      POLECAT_BROWSERS: ${POLECAT_BROWSERS:-4}
      POLECAT_HOST_DELAY: ${POLECAT_HOST_DELAY:-2}
      POLECAT_HOST_DELAY_MAX: ${POLECAT_HOST_DELAY_MAX:-30}
      POLECAT_HOST_PAUSE: ${POLECAT_HOST_PAUSE:-15}
      POLECAT_HOST_DAY: ${POLECAT_HOST_DAY:-200}
      POLECAT_HOUR: ${POLECAT_HOUR:-600}
      POLECAT_FETCHES: ${POLECAT_FETCHES:-16}
      POLECAT_ROBOTS: ${POLECAT_ROBOTS:-true}
      POLECAT_USER_AGENT: ${POLECAT_USER_AGENT:-}
      POLECAT_ALLOW_HOSTS: ${POLECAT_ALLOW_HOSTS:-}
      POLECAT_DENY_HOSTS: ${POLECAT_DENY_HOSTS:-}
      POLECAT_PASSAGES: ${POLECAT_PASSAGES:-4}
      POLECAT_PAGES: ${POLECAT_PAGES:-10}
      POLECAT_PAGES_MAX: ${POLECAT_PAGES_MAX:-50}
      POLECAT_ANSWER_SECONDS: ${POLECAT_ANSWER_SECONDS:-45}
      POLECAT_CACHE_HOURS: ${POLECAT_CACHE_HOURS:-24}
      POLECAT_CACHE_MB: ${POLECAT_CACHE_MB:-64}
      POLECAT_LOG: ${POLECAT_LOG:-warn,polecat_mcp=info}
    healthcheck:
      test: ["CMD", "/usr/local/bin/polecat-mcp", "--health"]
      interval: 30s
      start_period: 10s
    depends_on:
      crawl4ai: { condition: service_started }
    read_only: true
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]

  # Has no published port: only polecat-mcp reaches it.
  crawl4ai:
    image: unclecode/crawl4ai:${CRAWL4AI_VERSION:-0.9.7}
    restart: unless-stopped
    environment:
      CRAWL4AI_API_TOKEN: ${CRAWL4AI_API_TOKEN}
    shm_size: 1gb
    mem_limit: ${CRAWL4AI_MEMORY:-4g}
    cap_drop: [ALL]
    security_opt: ["no-new-privileges:true"]
```

Crawl4AI wants about 4 GB of memory. In the same folder:

```bash
(umask 077; for name in POLECAT_TOKEN CRAWL4AI_API_TOKEN; do echo "$name=$(openssl rand -hex 32)"; done > .env)
docker compose up -d
```

Connect an agent, here Claude Code:

```bash
claude mcp add --transport http polecat http://127.0.0.1:8738/mcp \
  --header "Authorization: Bearer $(sed -n 's/^POLECAT_TOKEN=//p' .env)"
```

## Settings

Put them into `.env`. The most useful ones:

| Variable | Meaning | Default |
|---|---|---|
| `POLECAT_HOST_DELAY` | Least seconds between requests to a site | `2` |
| `POLECAT_HOST_DAY`, `POLECAT_HOUR` | Requests a day to one site, and an hour to all | `200`, `600` |
| `POLECAT_ALLOW_HOSTS`, `POLECAT_DENY_HOSTS` | Only these sites, or never these | all, none |
| `POLECAT_PAGES`, `POLECAT_PAGES_MAX` | Pages that `site` reads, and the most a caller can ask for | `10`, `50` |
| `POLECAT_CACHE_HOURS` | How long the text of a page is kept in memory | `24` |

All settings, the diagram and the source: [github.com/jmaycon/polecat-mcp](https://github.com/jmaycon/polecat-mcp)

## License

MIT; the licences of the libraries inside are in `/usr/share/doc/polecat-mcp`. [Crawl4AI](https://github.com/unclecode/crawl4ai) runs as a separate service. This product includes software developed by UncleCode
(https://x.com/unclecode) as part of the Crawl4AI project (https://github.com/unclecode/crawl4ai).
