#!/usr/bin/env python3
"""Generate concise HMCL-style GitHub Release notes from PRs and commits."""

from __future__ import annotations

import json
import os
import re
import subprocess
import sys
import urllib.error
import urllib.request
from typing import Any


FIX_LABELS = {"bug", "fix", "bugfix", "hotfix", "regression"}
SKIP_PREFIXES = ("merge pull request #", "merge branch ", "merge remote-tracking branch ")
CONVENTIONAL_RE = re.compile(
    r"^(?P<type>feat|fix|bugfix|hotfix|perf|refactor|chore|build|ci|docs|style|test)"
    r"(?:\((?P<scope>[^)]+)\))?!?:\s*(?P<desc>.+)$",
    re.IGNORECASE,
)


def run_git(*args: str) -> str:
    result = subprocess.run(
        ["git", *args],
        capture_output=True,
        text=True,
        encoding="utf-8",
        check=False,
    )
    if result.returncode != 0:
        return ""
    return result.stdout.strip()


def github_get(url: str, token: str | None) -> Any:
    headers = {
        "Accept": "application/vnd.github+json",
        "User-Agent": "NovaClash-Release-Notes",
        "X-GitHub-Api-Version": "2022-11-28",
    }
    if token:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(url, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=15) as resp:
            return json.loads(resp.read().decode("utf-8"))
    except (urllib.error.URLError, TimeoutError, json.JSONDecodeError):
        return None


def find_previous_tag(current_ref: str) -> str:
    return run_git("describe", "--tags", "--abbrev=0", f"{current_ref}^")


def clean_title(raw: str) -> tuple[str, bool]:
    """Return (cleaned_description, is_fix_from_title)."""
    text = raw.strip()
    # Strip trailing PR number appended by squash merges, e.g. " (#42)"
    text = re.sub(r"\s*\(#\d+\)\s*$", "", text).strip()

    match = CONVENTIONAL_RE.match(text)
    if match:
        ctype = match.group("type").lower()
        scope = (match.group("scope") or "").strip()
        desc = match.group("desc").strip()
        is_fix = ctype in {"fix", "bugfix", "hotfix"}
        if scope:
            desc = f"[{scope}] {desc}"
        return desc, is_fix

    lower = text.lower()
    is_fix = (
        text.startswith("修复")
        or text.startswith("修正")
        or lower.startswith("fix ")
        or lower.startswith("bugfix ")
    )
    return text, is_fix


def format_authors(authors: list[str]) -> str:
    unique: list[str] = []
    seen: set[str] = set()
    for a in authors:
        name = a.strip()
        if not name or name.lower() in seen:
            continue
        seen.add(name.lower())
        unique.append(name)
    return f" (by {', '.join(unique)})" if unique else ""


def collect_entries(
    repo: str,
    prev_tag: str,
    current_ref: str,
    token: str | None,
) -> tuple[list[str], list[str]]:
    rev_range = f"{prev_tag}..{current_ref}" if prev_tag else current_ref
    fmt = "%H%x1f%h%x1f%s%x1f%an"
    args = ["log", "--no-merges", "--reverse", f"--format={fmt}", rev_range]
    if not prev_tag:
        args.insert(1, "-n")
        args.insert(2, "30")

    raw_log = run_git(*args)
    if not raw_log:
        return [], []

    changes: list[str] = []
    fixes: list[str] = []
    seen_prs: set[int] = set()

    for line in raw_log.splitlines():
        parts = line.split("\x1f")
        if len(parts) < 4:
            continue
        full_sha, short_sha, subject, commit_author = parts[0], parts[1], parts[2].strip(), parts[3].strip()
        if not subject or subject.lower().startswith(SKIP_PREFIXES):
            continue

        pr_info = None
        if repo and token:
            pulls = github_get(
                f"https://api.github.com/repos/{repo}/commits/{full_sha}/pulls",
                token,
            )
            if isinstance(pulls, list) and pulls:
                # Prefer merged PRs
                merged = [p for p in pulls if p.get("merged_at")]
                pr_info = merged[0] if merged else pulls[0]

        if pr_info and isinstance(pr_info, dict) and pr_info.get("number"):
            pr_num = int(pr_info["number"])
            if pr_num in seen_prs:
                continue
            seen_prs.add(pr_num)

            pr_title = str(pr_info.get("title") or subject)
            pr_url = str(pr_info.get("html_url") or f"https://github.com/{repo}/pull/{pr_num}")
            pr_labels = {
                str(lbl.get("name", "")).strip().lower()
                for lbl in (pr_info.get("labels") or [])
                if isinstance(lbl, dict)
            }
            pr_user = (pr_info.get("user") or {}).get("login") or commit_author
            desc, is_fix_title = clean_title(pr_title)
            is_fix = bool(pr_labels & FIX_LABELS) or is_fix_title
            bullet = f"- [#{pr_num}]({pr_url}): {desc}{format_authors([str(pr_user)])}"
        else:
            desc, is_fix = clean_title(subject)
            if repo:
                commit_url = f"https://github.com/{repo}/commit/{short_sha}"
                prefix = f"[{short_sha}]({commit_url})"
            else:
                prefix = f"`{short_sha}`"
            bullet = f"- {prefix}: {desc}{format_authors([commit_author])}"

        if is_fix:
            fixes.append(bullet)
        else:
            changes.append(bullet)

    return changes, fixes


def build_markdown(
    repo: str,
    prev_tag: str,
    current_ref: str,
    changes: list[str],
    fixes: list[str],
) -> str:
    sections: list[str] = []

    if changes:
        sections.append("\n".join(changes))

    if fixes:
        sections.append("错误修复：\n\n" + "\n".join(fixes))

    if not sections:
        sections.append("- 常规维护与构建更新")

    if repo and prev_tag and current_ref:
        sections.append(
            f"**完整变更对比**：[{prev_tag}...{current_ref}](https://github.com/{repo}/compare/{prev_tag}...{current_ref})"
        )

    return "\n\n".join(sections) + "\n"


def main() -> int:
    repo = os.environ.get("GITHUB_REPOSITORY", "SmailPang/NovaClash").strip()
    current_ref = (
        sys.argv[1]
        if len(sys.argv) > 1
        else os.environ.get("GITHUB_REF_NAME", "HEAD").strip()
    )
    out_path = sys.argv[2] if len(sys.argv) > 2 else ""
    token = os.environ.get("GH_TOKEN") or os.environ.get("GITHUB_TOKEN")

    prev_tag = find_previous_tag(current_ref)
    changes, fixes = collect_entries(repo, prev_tag, current_ref, token)
    md = build_markdown(repo, prev_tag, current_ref, changes, fixes)

    if out_path:
        with open(out_path, "w", encoding="utf-8", newline="\n") as f:
            f.write(md)
    else:
        sys.stdout.write(md)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
