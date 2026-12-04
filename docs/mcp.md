# MCP server

`lyricom-cli mcp` speaks the [Model Context Protocol](https://modelcontextprotocol.io) over stdio
(newline-delimited JSON-RPC 2.0), so AI agents can create and render Lyricom videos. Logs go to stderr only.

## Setup

Add it to your MCP client. For Claude Code, a project `.mcp.json`:

```json
{
  "mcpServers": {
    "lyricom": { "command": "C:\\path\\to\\lyricom-cli.exe", "args": ["mcp"] }
  }
}
```

## Tools

| Tool | Arguments | Result |
|---|---|---|
| `lyrics_to_code` | `lyrics` | The code version of the lyrics |
| `create_project` | `path`, optional `lyrics`, `song`, `title`, `artist`, `preset`, `overwrite` | Creates a `.lyricom` file (the path must end in `.lyricom`; an existing file is kept unless `overwrite` is true) |
| `get_project` | `path` | The project as JSON |
| `update_project` | `path`, `patch` | Applies a [JSON merge patch](https://www.rfc-editor.org/rfc/rfc7396), validates and saves. Only `.lyricom` paths are accepted. An invalid patch (wrong types, out-of-range numbers, non-local song or photo paths) leaves the file unchanged. |
| `render_video` | `path`, `out`, optional `format`, `with_audio`, `overwrite` | Renders and returns the output path and time taken. The format comes from `format`, else the `out` extension, else the project. Max 30 minutes of video. |
| `render_cover` | `path`, `out_dir`, optional `sizes`, `overwrite` | Saves cover images |
| `render_frame` | `path`, `t_ms`, `out`, optional `scale`, `overwrite` | Renders one PNG frame, useful for checking a look before a full render. `t_ms` must lie between `start_ms` and `end_ms` from `get_project`. |

`overwrite` defaults to false: the render tools fail instead of replacing an existing file (or, for `png`, writing into a non-empty folder). Videos are written to a `.partial` file and renamed only on success, so a failed render never destroys an earlier one.

Song and photo paths must be absolute local paths; network shares (`\\server\...`), URLs and relative paths are rejected.

The project fields an agent can patch are described in [project-format.md](project-format.md).

## Example patch

Turn on the Dreamy look and add a flash on code line 3:

```json
{ "fx": { "bloom": 0.6, "light_leak": 0.5 }, "lines": { "2": { "hit": "Flash" } } }
```
