import os
import sqlite3
from typing import Optional


def get_db_path() -> str:
    """Return the database path from DATABASE_PATH env var or default."""
    return os.environ.get('DATABASE_PATH', 'data/bookmarks.db')


def _connect(db_path: str) -> sqlite3.Connection:
    """Create and return a database connection with row_factory set."""
    conn = sqlite3.connect(db_path)
    conn.row_factory = sqlite3.Row
    return conn


def get_connection(db_path: str) -> sqlite3.Connection:
    """Create parent directories, initialize the schema and return a connection."""
    init_db(db_path)
    return _connect(db_path)


def init_db(db_path: str) -> None:
    """Initialize the database schema."""
    # Ensure the directory exists
    directory = os.path.dirname(db_path)
    if directory:
        os.makedirs(directory, exist_ok=True)

    conn = _connect(db_path)
    try:
        conn.execute("""
            CREATE TABLE IF NOT EXISTS bookmarks (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                title TEXT NOT NULL,
                url TEXT NOT NULL,
                tags TEXT NOT NULL DEFAULT ''
            )
        """)
        conn.commit()
    finally:
        conn.close()


def create_bookmark(db_path: str, title: str, url: str, tags: str = "") -> dict:
    """Create a new bookmark and return it as a dict."""
    conn = get_connection(db_path)
    try:
        cursor = conn.execute(
            "INSERT INTO bookmarks (title, url, tags) VALUES (?, ?, ?)",
            (title, url, tags)
        )
        conn.commit()
        bookmark_id = cursor.lastrowid
        row = conn.execute(
            "SELECT id, title, url, tags FROM bookmarks WHERE id = ?",
            (bookmark_id,)
        ).fetchone()
        return dict(row)
    finally:
        conn.close()


def list_bookmarks(db_path: str) -> list:
    """Return all bookmarks as a list of dicts."""
    conn = get_connection(db_path)
    try:
        rows = conn.execute(
            "SELECT id, title, url, tags FROM bookmarks ORDER BY id"
        ).fetchall()
        return [dict(row) for row in rows]
    finally:
        conn.close()


def get_bookmark(db_path: str, bookmark_id: int) -> Optional[dict]:
    """Return a bookmark by id, or None if not found."""
    conn = get_connection(db_path)
    try:
        row = conn.execute(
            "SELECT id, title, url, tags FROM bookmarks WHERE id = ?",
            (bookmark_id,)
        ).fetchone()
        if row is None:
            return None
        return dict(row)
    finally:
        conn.close()


def update_bookmark(
    db_path: str,
    bookmark_id: int,
    title: Optional[str],
    url: Optional[str],
    tags: Optional[str]
) -> Optional[dict]:
    """Update a bookmark by id. Returns updated bookmark dict or None if not found."""
    conn = get_connection(db_path)
    try:
        # Check if bookmark exists
        row = conn.execute(
            "SELECT id, title, url, tags FROM bookmarks WHERE id = ?",
            (bookmark_id,)
        ).fetchone()
        if row is None:
            return None

        current = dict(row)
        new_title = title if title is not None else current['title']
        new_url = url if url is not None else current['url']
        new_tags = tags if tags is not None else current['tags']

        conn.execute(
            "UPDATE bookmarks SET title = ?, url = ?, tags = ? WHERE id = ?",
            (new_title, new_url, new_tags, bookmark_id)
        )
        conn.commit()

        updated = conn.execute(
            "SELECT id, title, url, tags FROM bookmarks WHERE id = ?",
            (bookmark_id,)
        ).fetchone()
        return dict(updated)
    finally:
        conn.close()


def delete_bookmark(db_path: str, bookmark_id: int) -> bool:
    """Delete a bookmark by id. Returns True if deleted, False if not found."""
    conn = get_connection(db_path)
    try:
        cursor = conn.execute(
            "DELETE FROM bookmarks WHERE id = ?",
            (bookmark_id,)
        )
        conn.commit()
        return cursor.rowcount > 0
    finally:
        conn.close()
