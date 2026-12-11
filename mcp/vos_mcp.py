# /// script
# requires-python = ">=3.11"
# dependencies = ["mcp>=2.3,<3", "httpx>=0.27"]
# ///
"""MCP server for vector-obsidian-server (SPEC §9): exposes its REST API as MCP tools.

Configuration (environment):
    VOS_URL    base URL of the server, e.g. http://my-server:8080
    VOS_TOKEN  API token (`vector-obsidian-server admin token create --scopes write`)

Run: uv run --script mcp/vos_mcp.py   (stdio transport)
"""

import base64
import logging
import os
import pathlib
from typing import Any, Literal
from urllib.parse import quote

import httpx
from mcp.server.mcpserver import MCPServer
from mcp.server.mcpserver.exceptions import ToolError

URL = os.environ.get("VOS_URL", "http://127.0.0.1:8080").rstrip("/")
TOKEN = os.environ.get("VOS_TOKEN", "")

INSTRUCTIONS = """\
vector-obsidian-server: a shared knowledge base of Obsidian-style Markdown notes ("specs") plus a task
tracker, split into projects. Notes are in English and Russian; search works across both languages.

Projects
- Every note, task and attachment belongs to a project. project_id accepts the project id or its name.
- vos_project_list shows the projects you can use (names, descriptions). Pick the fitting one; if none
  fits, create one with vos_project_create only when the user wants a new project, and give it a clear
  name and description. Projects cannot be deleted through these tools.

Reading
- Start with vos_search (natural language, any language). Results are chunks with source_path,
  heading_path, chunk_text, tags and links; each link has `resolved` (the note/section it points to,
  null if missing). Use vos_spec_get to read a whole note before relying on it or changing it.

Writing notes
- Search first and update an existing note rather than creating a near-duplicate.
- path: relative to the project folder, ends in .md, e.g. "architecture/database.md". Not under
  attachments/ or a hidden folder such as .obsidian/ (the server rejects those).
- content: the Markdown body only. frontmatter is a separate object and is strict: title (string) and
  tags (list) are required; date, aliases, status, project are optional; any other key is rejected.
  `template: <name>` on create starts the note from templates/<name>.md.
- vos_spec_update replaces the whole body (it does not append): read the note, edit, send it all back.
  Omitting frontmatter keeps the existing one.
- Link notes with [[note]], [[note#Heading]] or [[note|label]]; embed attachments with ![[file.png]];
  inline #tags are indexed. Everything written through these tools is searchable immediately;
  vos_ingest is only needed after files were changed directly on the server.

Tasks
- Set assignee_type ("agent" or "human") and assignee_id explicitly; priority 1 is highest, 4 lowest.
- Agent loop: vos_task_poll(assignee_id) → set status "in_progress" → do the work → "done" (or
  "blocked" with a description). Remember the updated_at and id of the last task you received and pass
  them as since / since_id next time to get only newer changes.

Attachments
- path is relative to the project's attachments/ folder. local_file / save_to are paths on the machine
  running this MCP server. Replacing an existing file needs overwrite=true.

Deleting notes or attachments is permanent (no trash): confirm with the user first.
"""

mcp = MCPServer("vector-obsidian-server", instructions=INSTRUCTIONS)
logging.getLogger("httpx").setLevel(logging.WARNING)  # no per-request log lines
http = httpx.Client(base_url=URL, headers={"Authorization": f"Bearer {TOKEN}"}, timeout=60)

TaskStatus = Literal["open", "in_progress", "review", "done", "blocked"]


def call(method: str, path: str, **kwargs: Any) -> Any:
    """Send a request; decode JSON if any. Failures raise ToolError, whose message the model sees."""
    try:
        res = http.request(method, path, **kwargs)
    except httpx.HTTPError as e:
        raise ToolError(f"cannot reach {URL}: {e}") from e
    if res.is_error:
        try:
            body = res.json()
            detail = f"{body.get('error')}: {body.get('message')}"
        except ValueError:
            detail = res.text or res.reason_phrase
        raise ToolError(f"{method} {path} → HTTP {res.status_code} {detail}")
    if res.status_code == 204 or not res.content:
        return None
    return res.json() if res.headers.get("content-type", "").startswith("application/json") else res.content


def vault_path(path: str) -> str:
    """URL path for a vault-relative file (keeps `/`, encodes the rest, e.g. Cyrillic names)."""
    return quote(path.strip("/"), safe="/")


@mcp.tool()
def vos_search(query: str, project_ids: list[str] | None = None, limit: int = 10) -> dict:
    """Hybrid (meaning + keyword) search over the knowledge base, English and Russian.

    Returns chunks with source_path, heading_path, chunk_text, tags and resolved [[wikilinks]].
    project_ids: project ids or names to search in (default: every project the token can see).
    """
    return call("POST", "/search", json={"query": query, "project_ids": project_ids, "limit": limit})


@mcp.tool()
def vos_project_list() -> dict:
    """The projects this token can use: id, name, description, vault_path, created_at."""
    return {"projects": call("GET", "/projects")}


@mcp.tool()
def vos_project_create(name: str, description: str | None = None) -> dict:
    """Create a project (its folder is <vault>/<name> on the server).

    name: up to 64 letters (any script), digits, '-', '_' or '.', no spaces, not starting with '-' or '.'.

    Only when the user wants a new project; check vos_project_list first.
    """
    return call("POST", "/projects", json={"name": name, "description": description})


@mcp.tool()
def vos_ingest(project_id: str) -> dict:
    """Re-index a project's vault folder (unchanged files are skipped). Use after bulk edits on disk."""
    return call("POST", f"/projects/{quote(project_id)}/ingest")


@mcp.tool()
def vos_spec_get(project_id: str, path: str) -> dict:
    """Read a whole note: frontmatter and Markdown body. path is relative to the project folder."""
    return call("GET", f"/specs/{vault_path(path)}", params={"project_id": project_id})


@mcp.tool()
def vos_spec_create(project_id: str, path: str, content: str, frontmatter: dict) -> dict:
    """Create a Markdown note (fails if it exists). Indexed before this returns.

    frontmatter is strict: title (str) and tags (list) are required; date, aliases, status,
    project are optional; no other keys. `template: <name>` starts from templates/<name>.md.
    """
    return call("POST", "/specs", json={"project_id": project_id, "path": path, "content": content, "frontmatter": frontmatter})


@mcp.tool()
def vos_spec_update(project_id: str, path: str, content: str | None = None, frontmatter: dict | None = None) -> dict:
    """Replace a note's body and/or frontmatter (whichever is given; the other is kept)."""
    body: dict[str, Any] = {"project_id": project_id}
    if content is not None:
        body["content"] = content
    if frontmatter is not None:
        body["frontmatter"] = frontmatter
    return call("PUT", f"/specs/{vault_path(path)}", json=body)


@mcp.tool()
def vos_spec_delete(project_id: str, path: str) -> str:
    """Delete a note file and its index entries."""
    call("DELETE", f"/specs/{vault_path(path)}", params={"project_id": project_id})
    return f"deleted {path}"


@mcp.tool()
def vos_task_create(project_id: str, title: str, description: str | None = None, assignee_type: Literal["agent", "human"] | None = "agent",
                    assignee_id: str | None = "pi_001", priority: int = 3, tags: list[str] | None = None) -> dict:
    """Create a task (priority 1 = highest … 4)."""
    return call("POST", "/tasks", json={"project_id": project_id, "title": title, "description": description, "assignee_type": assignee_type,
                                        "assignee_id": assignee_id, "priority": priority, "tags": tags})


@mcp.tool()
def vos_task_poll(assignee_id: str, since: str | None = None, since_id: str | None = None, status: TaskStatus | None = None) -> dict:
    """Tasks of an assignee changed after a cursor, oldest change first.

    Pass the updated_at and id of the last task you received as since / since_id to get only newer changes.
    """
    params = {k: v for k, v in {"assignee_id": assignee_id, "since": since, "since_id": since_id, "status": status}.items() if v}
    return {"tasks": call("GET", "/tasks", params=params)}


@mcp.tool()
def vos_task_update(task_id: str, status: TaskStatus | None = None, title: str | None = None, description: str | None = None,
                    priority: int | None = None) -> dict:
    """Update a task, e.g. status="done" when finished (sets completed_at)."""
    body = {k: v for k, v in {"status": status, "title": title, "description": description, "priority": priority}.items() if v is not None}
    return call("PATCH", f"/tasks/{quote(task_id)}", json=body)


@mcp.tool()
def vos_attachment_upload(project_id: str, path: str, local_file: str | None = None, content_base64: str | None = None,
                          overwrite: bool = False) -> dict:
    """Upload a binary file to the project's attachments/ folder (path relative to it).

    Give either local_file (a path on this machine) or content_base64. An existing file is only
    replaced with overwrite=True.
    """
    if (local_file is None) == (content_base64 is None):
        raise ToolError("give exactly one of local_file or content_base64")
    try:
        data = pathlib.Path(local_file).expanduser().read_bytes() if local_file else base64.b64decode(content_base64)
    except (OSError, ValueError) as e:
        raise ToolError(f"cannot read the upload: {e}") from e
    fields = {"project_id": project_id, "path": path, "overwrite": "true" if overwrite else "false"}
    return call("POST", "/attachments", data=fields, files={"file": (pathlib.PurePath(path).name, data)})


@mcp.tool()
def vos_attachment_download(project_id: str, path: str, save_to: str | None = None) -> str:
    """Download an attachment: saved to save_to (a path on this machine) if given, else returned as base64."""
    data = call("GET", f"/attachments/{vault_path(path)}", params={"project_id": project_id})
    if save_to:
        target = pathlib.Path(save_to).expanduser()
        try:
            target.write_bytes(data)
        except OSError as e:
            raise ToolError(f"cannot save to {target}: {e}") from e
        return f"saved {len(data)} bytes to {target}"
    return base64.b64encode(data).decode()


@mcp.tool()
def vos_attachment_delete(project_id: str, path: str) -> str:
    """Delete an attachment."""
    call("DELETE", f"/attachments/{vault_path(path)}", params={"project_id": project_id})
    return f"deleted {path}"


if __name__ == "__main__":
    if not TOKEN:
        raise SystemExit("VOS_TOKEN is not set")
    mcp.run()
