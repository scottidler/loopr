import os
import tempfile
import pytest
from fastapi.testclient import TestClient

os.environ["DATABASE_PATH"] = tempfile.mktemp(suffix=".db")

from main import app  # noqa: E402

client = TestClient(app)


@pytest.fixture(autouse=True)
def clean_db():
    """Use a fresh in-memory-like DB for each test."""
    db_path = tempfile.mktemp(suffix=".db")
    os.environ["DATABASE_PATH"] = db_path
    yield
    if os.path.exists(db_path):
        os.remove(db_path)


def test_health():
    response = client.get("/health")
    assert response.status_code == 200
    assert response.json() == {"status": "ok"}


def test_create_bookmark():
    response = client.post(
        "/bookmarks",
        json={"title": "Example", "url": "https://example.com"},
    )
    assert response.status_code == 201
    assert isinstance(response.json()["id"], int)


def test_list_empty():
    response = client.get("/bookmarks")
    assert response.json() == []


def test_list_after_create():
    client.post("/bookmarks", json={"title": "Example", "url": "https://example.com"})
    response = client.get("/bookmarks")
    assert len(response.json()) == 1


def test_get_bookmark():
    create_resp = client.post(
        "/bookmarks",
        json={"title": "Fetchable", "url": "https://example.com"},
    )
    bookmark_id = create_resp.json()["id"]
    response = client.get(f"/bookmarks/{bookmark_id}")
    assert response.status_code == 200
    assert response.json()["id"] == bookmark_id


def test_get_not_found():
    response = client.get("/bookmarks/9999")
    assert response.status_code == 404


def test_update_bookmark():
    create_resp = client.post(
        "/bookmarks",
        json={"title": "Original", "url": "https://example.com"},
    )
    bookmark_id = create_resp.json()["id"]
    response = client.put(
        f"/bookmarks/{bookmark_id}",
        json={"title": "Updated"},
    )
    assert response.json()["title"] == "Updated"


def test_update_not_found():
    response = client.put(
        "/bookmarks/9999",
        json={"title": "Updated"},
    )
    assert response.status_code == 404


def test_delete_bookmark():
    create_resp = client.post(
        "/bookmarks",
        json={"title": "To Delete", "url": "https://example.com"},
    )
    created_id = create_resp.json()["id"]
    response = client.delete(f"/bookmarks/{created_id}")
    assert response.json() == {"deleted": created_id}
    follow_up = client.get(f"/bookmarks/{created_id}")
    assert follow_up.status_code == 404


def test_delete_not_found():
    response = client.delete("/bookmarks/9999")
    assert response.status_code == 404
