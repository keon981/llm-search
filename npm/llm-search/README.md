# @keon981/llm-search

Prebuilt binary for the llm-search MCP server: web search, page fetching, and research reports for AI coding agents. No Rust toolchain needed.

- Search with `quick`, `deep`, `verify`, or `research` mode across Brave, Tavily, Exa, TinyFish, Firecrawl, and Keenable.
- Choose the providers for each mode, or switch for one call by asking for it: `--quick exa`, `--research tinyfish`.
- One API key is enough to start.

```bash
npm install -g @keon981/llm-search
claude mcp add llm-search -s user -e BRAVE_API_KEY=... -e TAVILY_API_KEY=... -- llm-search
```

See https://github.com/keon981/llm-search for tools and configuration.
