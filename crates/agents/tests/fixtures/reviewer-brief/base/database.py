import os
import sqlite3
from typing import Optional


def get_db_path() -> str:
    """Return the database path from env var or default."""
    return os.environ.get("DATABASE_PATH", "data/bookmarks.db")


def _get_connection(db_path: str) -> sqlite3.Connection:
    """Create and return a database connection with the schema initialized."""
    os.makedirs(os.path.dirname(db_path) if os.path.dirname(db_path) else ".", exist_ok=True)
    conn = sqlite3.connect(db_path)
    conn.row_factory = sqlite3.Row
    _init_schema(conn)
    return conn


def _init_schema(conn: sqlite3.Connection) -> None:
    """Initialize the database schema."""
    conn.execute("""
        CREATE TABLE IF NOT EXISTS bookmarks (
            id    INTEGER PRIMARY KEY AUTOINCREMENT,
            title TEXT    NOT NULL,
            url   TEXT    NOT NULL,
            tags  TEXT    NOT NULL DEFAULT ''
        )
    """)
    conn.commit()


def _row_to_dict(row: sqlite3.Row) -> dict:
    """Convert a sqlite3.Row to a plain dict."""
    return {
        "id": row["id"],
        "title": row["title"],
        "url": row["url"],
        "tags": row["tags"],
    }


def create_bookmark(db_path: str, title: str, url: str, tags: str = "") -> dict:
    """Insert a new bookmark and return it as a dict."""
    conn = _get_connection(db_path)
    try:
        cursor = conn.execute(
            "INSERT INTO bookmarks (title, url, tags) VALUES (?, ?, ?)",
            (title, url, tags),
        )
        conn.commit()
        row = conn.execute(
            "SELECT * FROM bookmarks WHERE id = ?", (cursor.lastrowid,)
        ).fetchone()
        return _row_to_dict(row)
    finally:
        conn.close()


def list_bookmarks(db_path: str) -> list:
    """Return all bookmarks as a list of dicts."""
    conn = _get_connection(db_path)
    try:
        rows = conn.execute("SELECT * FROM bookmarks ORDER BY id").fetchall()
        return [_row_to_dict(r) for r in rows]
    finally:
        conn.close()


def get_bookmark(db_path: str, bookmark_id: int) -> Optional[dict]:
    """Return a single bookmark by id, or None if not found."""
    conn = _get_connection(db_path)
    try:
        row = conn.execute(
            "SELECT * FROM bookmarks WHERE id = ?", (bookmark_id,)
        ).fetchone()
        return _row_to_dict(row) if row else None
    finally:
        conn.close()


def update_bookmark(
    db_path: str,
    bookmark_id: int,
    title: Optional[str],
    url: Optional[str],
    tags: Optional[str],
) -> Optional[dict]:
    """Update a bookmark's fields (only non-None values are changed) and return it.
    Returns None if the bookmark does not exist.
    """
    conn = _get_connection(db_path)
    try:
        row = conn.execute(
            "SELECT * FROM bookmarks WHERE id = ?", (bookmark_id,)
        ).fetchone()
        if row is None:
            return None
        new_title = title if title is not None else row["title"]
        new_url = url if url is not None else row["url"]
        new_tags = tags if tags is not None else row["tags"]
        conn.execute(
            "UPDATE bookmarks SET title = ?, url = ?, tags = ? WHERE id = ?",
            (new_title, new_url, new_tags, bookmark_id),
        )
        conn.commit()
        updated = conn.execute(
            "SELECT * FROM bookmarks WHERE id = ?", (bookmark_id,)
        ).fetchone()
        return _row_to_dict(updated)
    finally:
        conn.close()


def delete_bookmark(db_path: str, bookmark_id: int) -> bool:
    """Delete a bookmark by id. Returns True if deleted, False if not found."""
    conn = _get_connection(db_path)
    try:
        cursor = conn.execute(
            "DELETE FROM bookmarks WHERE id = ?", (bookmark_id,)
        )
        conn.commit()
        return cursor.rowcount > 0
    finally:
        conn.close()
