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
import datetime
import logging
import os
import pathlib
import re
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
- Every task has a page: a note at tasks/<slug>.md in its project that holds the task's context in four
  sections: Analysis (what is known: the request, findings, causes), Plan (steps, decisions, open
  questions), Resolution (what was done and the outcome; "_Open._" until then) and Revisions (a dated
  log, newest last, of every change to the plan, the resolution or the status, with the reason).
- vos_task_create makes the task and its page together and records the page path in the task's
  metadata.page; put the detail in analysis/plan, keep description to one or two lines.
  vos_task_get returns a task with its page.
- Keep the page current: read it before working on the task; edit it with vos_spec_get /
  vos_spec_update as analysis and plan change; write Resolution when finishing. vos_task_update adds a
  Revisions line by itself when the status changes (pass revision_note to say why) and keeps the page's
  frontmatter status in step; add Revisions lines yourself for other edits to the page.
- When moving tasks in from elsewhere (Notion, issues, chat), bring the whole context into the page:
  the original request verbatim, investigations, plans and outcomes, plus a link to the source.
- Leave the assignee empty: for now the owner is the only one working on tasks.
- Statuses: open, in_progress, review, done, blocked; priority 1 is highest, 4 lowest.
  vos_task_list filters by project, status and tags. To follow changes, pass the updated_at and id of
  the last task you received as since / since_id.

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


TASK_PAGE_SECTIONS = ("Analysis", "Plan", "Resolution", "Revisions")


def slugify(title: str) -> str:
    """File name for a task page: lowercase words of any script joined by '-', at most 60 chars."""
    words = re.findall(r"\w+", title.lower())
    return "-".join(words)[:60].strip("-_") or "task"


def add_revision(body: str, line: str) -> str:
    """Append a line at the end of the page's ## Revisions section (adding the section if missing)."""
    match = re.search(r"^## Revisions[ \t]*$", body, re.MULTILINE)
    if not match:
        return f"{body.rstrip()}\n\n## Revisions\n\n{line}\n"
    following = re.search(r"^## ", body[match.end():], re.MULTILINE)
    cut = match.end() + following.start() if following else len(body)
    section = body[:cut].rstrip()
    return f"{section}\n{line}\n" + (f"\n{body[cut:]}" if following else "")


def free_page_path(project_id: str, slug: str) -> str:
    """tasks/<slug>.md, or tasks/<slug>-2.md, -3.md … if taken."""
    for n in range(1, 100):
        path = f"tasks/{slug}.md" if n == 1 else f"tasks/{slug}-{n}.md"
        if not http.get(f"/specs/{vault_path(path)}", params={"project_id": project_id}).is_success:
            return path
    raise ToolError(f"too many task pages named tasks/{slug}*.md")


def today() -> str:
    return datetime.date.today().isoformat()


@mcp.tool()
def vos_task_create(project_id: str, title: str, description: str | None = None, analysis: str | None = None,
                    plan: str | None = None, priority: int = 3, tags: list[str] | None = None) -> dict:
    """Create a task and its page tasks/<slug>.md (sections Analysis, Plan, Resolution, Revisions).

    description: one or two lines. analysis / plan: Markdown for those sections of the page (the
    detail goes here). priority 1 = highest … 4. Returns the task and the page path.
    """
    page = free_page_path(project_id, slugify(title))
    task = call("POST", "/tasks", json={"project_id": project_id, "title": title, "description": description,
                                        "priority": priority, "tags": tags, "metadata": {"page": page}})
    sections = {
        "Analysis": analysis or "_Not analysed yet._",
        "Plan": plan or "_No plan yet._",
        "Resolution": "_Open._",
        "Revisions": f"- {today()}: created.",
    }
    body = f"Task `{task['id']}`\n\n" + "\n\n".join(f"## {k}\n\n{v.strip()}" for k, v in sections.items()) + "\n"
    frontmatter = {"title": title, "tags": ["task", *(tags or [])], "date": today(), "status": task["status"]}
    try:
        call("POST", "/specs", json={"project_id": project_id, "path": page, "content": body, "frontmatter": frontmatter})
    except ToolError as e:
        call("DELETE", f"/tasks/{quote(task['id'])}")  # no task without its page
        raise ToolError(f"task not created, its page failed: {e}") from e
    return {"task": task, "page": page}


@mcp.tool()
def vos_task_get(task_id: str) -> dict:
    """A task with its page (frontmatter and Markdown body; null if the task has no page)."""
    task = call("GET", f"/tasks/{quote(task_id)}")
    page = (task.get("metadata") or {}).get("page")
    if not page:
        return {"task": task, "page": None, "page_content": None}
    try:
        content = call("GET", f"/specs/{vault_path(page)}", params={"project_id": task["project_id"]})
    except ToolError as e:
        content = {"error": f"page unreadable: {e}"}
    return {"task": task, "page": page, "page_content": content}


@mcp.tool()
def vos_task_list(project_id: str | None = None, status: TaskStatus | None = None, tags: list[str] | None = None,
                  since: str | None = None, since_id: str | None = None, limit: int = 50) -> dict:
    """List tasks, optionally of one project, with a status, or having all the given tags.

    With since / since_id (the updated_at and id of the last task you received) only tasks changed
    after it are returned, oldest change first.
    """
    params: dict[str, Any] = {"project_ids": project_id, "status": status, "tags": ",".join(tags or []),
                              "since": since, "since_id": since_id, "limit": limit}
    return {"tasks": call("GET", "/tasks", params={k: v for k, v in params.items() if v})}


@mcp.tool()
def vos_task_update(task_id: str, status: TaskStatus | None = None, title: str | None = None, description: str | None = None,
                    priority: int | None = None, revision_note: str | None = None) -> dict:
    """Update a task, e.g. status="done" when finished (sets completed_at).

    A status change (or a revision_note) is logged in the Revisions section of the task's page, and the
    page's frontmatter status follows the task. Write the Resolution section yourself before "done".
    """
    before = call("GET", f"/tasks/{quote(task_id)}")
    body = {k: v for k, v in {"status": status, "title": title, "description": description, "priority": priority}.items() if v is not None}
    task = call("PATCH", f"/tasks/{quote(task_id)}", json=body) if body else before
    page = (task.get("metadata") or {}).get("page")
    changed = task["status"] != before["status"]
    if page and (changed or revision_note):
        parts = [f"status {before['status']} → {task['status']}"] if changed else []
        parts += [revision_note.strip()] if revision_note else []
        line = f"- {today()}: " + ". ".join(parts)
        spec_path = f"/specs/{vault_path(page)}"
        try:
            current = call("GET", spec_path, params={"project_id": task["project_id"]})
            frontmatter = {**(current.get("frontmatter") or {}), "status": task["status"]}
            call("PUT", spec_path, json={"project_id": task["project_id"], "content": add_revision(current["content"], line),
                                         "frontmatter": frontmatter})
        except ToolError as e:
            raise ToolError(f"task updated, but its page {page} was not: {e}. Add the Revisions line by hand.") from e
    return task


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
