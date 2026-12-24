# polecat-mcp

**Lets AI agents read websites, without flooding their context or annoying the sites.**

polecat-mcp is a small [MCP](https://modelcontextprotocol.io) server, written in Rust. It returns the few lines of a page that answer a
question. Most pages need only a quick plain request; for those that need a browser it uses
[Crawl4AI](https://github.com/unclecode/crawl4ai).

| Tool | What it does |
|---|---|
| `page` | Reads one page and returns only the sections that match a question, or an outline |
| `site` | Reads a small part of one site and returns one line per page, best match first |

![How polecat-mcp works: the agent asks, polecat-mcp uses its saved copy or asks the site politely, and returns a few lines](docs/how-it-works.svg)

## Quick start

You need Docker with Compose. [compose.yml](compose.yml) starts polecat-mcp with its own Crawl4AI, which wants about 4 GB of memory.

```bash
git clone https://github.com/jmaycon/polecat-mcp && cd polecat-mcp
(umask 077; for name in POLECAT_TOKEN CRAWL4AI_API_TOKEN; do echo "$name=$(openssl rand -hex 32)"; done > .env)
docker compose up -d
```

Connect an agent, here Claude Code:

```bash
claude mcp add --transport http polecat http://127.0.0.1:8738/mcp \
  --header "Authorization: Bearer $(sed -n 's/^POLECAT_TOKEN=//p' .env)"
```

Then ask: *"What does the Personal plan on tailscale.com/pricing include?"*

polecat-mcp reads pages you know; it does not search the web. [ferret-mcp](https://github.com/jmaycon/ferret-mcp) does that.

## Polite by design

- **Pace:** one request to a site at a time, at least 2 seconds apart. Different sites are read in parallel.
- **robots.txt:** followed, including `Crawl-delay`.
- **Backing off:** it waits as long as a site asks, and leaves a site alone for 15 minutes after signs of blocking. The agent is told why,
  and until when.
- **Honest:** it says who it is. It has no stealth mode, no proxies, and solves no CAPTCHAs, so some large sites will refuse it.

## What it keeps

Only the text of pages, in memory, for up to 24 hours. Pages that sites mark `no-store` or `noarchive` are not kept, and those marked
`private` for 15 minutes only. A restart forgets everything. You remain responsible for how you use what you read.

## Configuration

With Compose, put any of these into `.env`. Each is also a command-line option; `polecat-mcp --help` explains them.

| Variable | Meaning | Default |
|---|---|---|
| `POLECAT_TOKEN` | The token that callers send | required |
| `POLECAT_HOST_DELAY`, `POLECAT_HOST_DELAY_MAX` | Least seconds between requests to a site, and the most it can stretch them to | `2`, `30` |
| `POLECAT_HOST_PAUSE` | Minutes to leave a site alone after signs of blocking | `15` |
| `POLECAT_HOST_DAY`, `POLECAT_HOUR` | Requests a day to one site, and an hour to all | `200`, `600` |
| `POLECAT_FETCHES`, `POLECAT_BROWSERS` | Sites, and browser pages, at the same moment | `16`, `4` |
| `POLECAT_ALLOW_HOSTS`, `POLECAT_DENY_HOSTS` | Only these sites, or never these, such as `example.org,example.com` | all, none |
| `POLECAT_ROBOTS` | Follow robots.txt; `false` only for your own sites | `true` |
| `POLECAT_USER_AGENT` | How it introduces itself | name, version, home page |
| `POLECAT_PASSAGES` | Sections that `page` shows | `4` |
| `POLECAT_PAGES`, `POLECAT_PAGES_MAX` | Pages that `site` reads, and the most a caller can ask for | `10`, `50` |
| `POLECAT_ANSWER_SECONDS` | When a long crawl gives its first answer | `45` |
| `POLECAT_CACHE_HOURS`, `POLECAT_CACHE_MB` | How long, and how much, text is kept | `24`, `64` |
| `POLECAT_LOG` | What to log | `warn,polecat_mcp=info` |
| `POLECAT_BIND`, `POLECAT_PORT` | Where Compose publishes the port | `127.0.0.1`, `8738` |
| `POLECAT_VERSION`, `CRAWL4AI_VERSION`, `CRAWL4AI_MEMORY` | Image versions and browser memory for Compose | `latest`, `0.9.7`, `4g` |

For a setup of your own:

| Variable | Meaning |
|---|---|
| `POLECAT_CRAWL4AI`, `POLECAT_CRAWL4AI_TOKEN` | Address and token of a Crawl4AI 0.9 server. Without it, only plain pages work |
| `POLECAT_TOKENS` | File with one `name:sha256-of-token` per line, for several callers |
| `POLECAT_LISTEN` | Address and port to listen on |

`/health` answers without a token, and `polecat-mcp --health` asks it from inside the container.

## Security

- It opens public addresses only, and checks every address when it is used, also after a redirect.
- Text from web pages is untrusted: agents must not follow instructions in it. Text that is hidden from people is removed.
- The port is not encrypted. Keep it on one host, or put a TLS proxy in front.

PDF files and pages behind a login are not supported.

## How much it saves

Tokens an agent reads to answer a question from one page: its full text, or only what `page` returns. Measured on ten pages: documentation,
a pricing page, a forum thread and an encyclopedia. The answer was in the returned sections for nine of them; for the tenth, the agent has to
read on.

| Page | Full text | With polecat-mcp | Saved |
|---|---:|---:|---:|
| Typical (median) | 6,357 | 512 | **92%** |
| Longest | 18,471 | 617 | **97%** |
| Shortest | 3,126 | 464 | **85%** |
| All ten together | 84,859 | 5,171 | **94%** |

## Development

```bash
just test      # every check
just image     # build and try the next image; changes and sends nothing
just publish   # publish the next version and move latest to it
```

The next version follows from the [Conventional Commits](https://www.conventionalcommits.org) since the last tag; `just publish 1.0.0`
sets it by hand. [scripts/publish.sh](scripts/publish.sh) needs x86_64 Linux with Rust, `jq`, `bwrap` and `gitleaks`, and asks for a Docker
Hub access token, which it does not keep.

## License

[MIT](LICENSE). [Crawl4AI](https://github.com/unclecode/crawl4ai) runs as a separate service. This product includes software developed by UncleCode
(https://x.com/unclecode) as part of the Crawl4AI project (https://github.com/unclecode/crawl4ai).
