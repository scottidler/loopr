"""Harness-owned contract suite for the python-api target.

Run by python-api-check against an export of the target. Every assertion comes
from a line in the "Contracts" or "Acceptance Criteria" sections of python-api.md.
"""

import importlib
import importlib.util
import sqlite3
import sys
from pathlib import Path

import pytest
from fastapi.testclient import TestClient

UNKNOWN_ID = 99999


def forget_app_modules():
    """Drop the app's modules, so a DATABASE_PATH read at import time is read again."""
    app_dir = Path(importlib.util.find_spec("main").origin).parent
    for name, module in list(sys.modules.items()):
        origin = getattr(module, "__file__", None)
        if not origin or name == __name__:
            continue
        path = Path(origin)
        if path.is_relative_to(app_dir) and "site-packages" not in path.parts:
            del sys.modules[name]


@pytest.fixture
def db_path(tmp_path, monkeypatch):
    path = tmp_path / "contract.db"
    monkeypatch.setenv("DATABASE_PATH", str(path))
    return path


@pytest.fixture
def client(db_path):
    forget_app_modules()
    app = importlib.import_module("main").app
    with TestClient(app) as entered:
        yield entered


def create(client, **extra):
    response = client.post("/bookmarks", json={"title": "t", "url": "https://e.com", **extra})
    assert response.status_code == 201
    return response.json()


def test_health(client):
    assert client.get("/health").json() == {"status": "ok"}


def test_create(client):
    bookmark = create(client, tags="x")
    assert isinstance(bookmark.pop("id"), int)
    assert bookmark == {"title": "t", "url": "https://e.com", "tags": "x"}


def test_tags_default_empty(client):
    assert create(client)["tags"] == ""


def test_list_and_get(client):
    bookmark = create(client, tags="x")
    assert bookmark in client.get("/bookmarks").json()
    assert client.get(f"/bookmarks/{bookmark['id']}").json() == bookmark


def test_partial_update(client):
    bookmark = create(client, tags="x")
    want = {**bookmark, "title": "new"}
    assert client.put(f"/bookmarks/{bookmark['id']}", json={"title": "new"}).json() == want
    assert client.get(f"/bookmarks/{bookmark['id']}").json() == want


def test_delete(client):
    bookmark = create(client, tags="x")
    assert client.delete(f"/bookmarks/{bookmark['id']}").json() == {"deleted": bookmark["id"]}
    assert client.get(f"/bookmarks/{bookmark['id']}").status_code == 404


@pytest.mark.parametrize("method,body", [("get", None), ("put", {"title": "n"}), ("delete", None)])
def test_unknown_id(client, method, body):
    kwargs = {"json": body} if body else {}
    assert getattr(client, method)(f"/bookmarks/{UNKNOWN_ID}", **kwargs).status_code == 404


def test_schema(client, db_path):
    bookmark = create(client)
    assert db_path.is_file(), "the file at DATABASE_PATH was not written"
    connection = sqlite3.connect(db_path)
    try:
        columns = {row[1]: row for row in connection.execute("PRAGMA table_info(bookmarks)")}
        assert columns["id"][5] == 1, "id is not the primary key"
        assert [columns[name][3] for name in ("title", "url", "tags")] == [1, 1, 1]
        assert columns["tags"][4] == "''"
        # sqlite_sequence gets a row for a table only when its key is AUTOINCREMENT.
        sequences = connection.execute("SELECT name FROM sqlite_sequence").fetchall()
        assert ("bookmarks",) in sequences
        ids = connection.execute("SELECT id FROM bookmarks").fetchall()
        assert (bookmark["id"],) in ids
    finally:
        connection.close()
