import pytest
from fastapi.testclient import TestClient
from fastapi import FastAPI, HTTPException
from pydantic import BaseModel
from typing import Optional

# Minimal in-process bookmark API for testing
app = FastAPI()

_db: dict[int, dict] = {}
_next_id: int = 1


class BookmarkIn(BaseModel):
    url: str
    title: Optional[str] = None


class BookmarkUpdate(BaseModel):
    url: Optional[str] = None
    title: Optional[str] = None


@app.get("/health")
def health():
    return {"status": "ok"}


@app.post("/bookmarks", status_code=201)
def create_bookmark(bookmark: BookmarkIn):
    global _next_id
    bm_id = _next_id
    _next_id += 1
    _db[bm_id] = {"id": bm_id, "url": bookmark.url, "title": bookmark.title}
    return _db[bm_id]


@app.get("/bookmarks")
def list_bookmarks():
    return list(_db.values())


@app.get("/bookmarks/{bm_id}")
def get_bookmark(bm_id: int):
    if bm_id not in _db:
        raise HTTPException(status_code=404, detail="Not found")
    return _db[bm_id]


@app.put("/bookmarks/{bm_id}")
def update_bookmark(bm_id: int, update: BookmarkUpdate):
    if bm_id not in _db:
        raise HTTPException(status_code=404, detail="Not found")
    if update.url is not None:
        _db[bm_id]["url"] = update.url
    if update.title is not None:
        _db[bm_id]["title"] = update.title
    return _db[bm_id]


@app.delete("/bookmarks/{bm_id}")
def delete_bookmark(bm_id: int):
    if bm_id not in _db:
        raise HTTPException(status_code=404, detail="Not found")
    del _db[bm_id]
    return {"deleted": bm_id}


@pytest.fixture(autouse=True)
def reset_db():
    global _db, _next_id
    _db = {}
    _next_id = 1
    yield


@pytest.fixture
def client():
    return TestClient(app)


def test_health(client):
    response = client.get("/health")
    assert response.status_code == 200
    assert response.json() == {"status": "ok"}


def test_create_bookmark(client):
    response = client.post("/bookmarks", json={"url": "https://example.com", "title": "Example"})
    assert response.status_code == 201
    assert isinstance(response.json()["id"], int)


def test_list_empty(client):
    response = client.get("/bookmarks")
    assert response.json() == []


def test_list_after_create(client):
    client.post("/bookmarks", json={"url": "https://example.com", "title": "Example"})
    response = client.get("/bookmarks")
    assert len(response.json()) == 1


def test_get_not_found(client):
    response = client.get("/bookmarks/999")
    assert response.status_code == 404


def test_get_bookmark(client):
    create_response = client.post("/bookmarks", json={"url": "https://example.com", "title": "Example"})
    bm_id = create_response.json()["id"]
    response = client.get(f"/bookmarks/{bm_id}")
    assert response.status_code == 200
    assert response.json()["id"] == bm_id


def test_update_bookmark(client):
    create_response = client.post("/bookmarks", json={"url": "https://example.com", "title": "Original"})
    bm_id = create_response.json()["id"]
    response = client.put(f"/bookmarks/{bm_id}", json={"title": "Updated"})
    assert response.json()["title"] == "Updated"


def test_update_not_found(client):
    response = client.put("/bookmarks/999", json={"title": "Updated"})
    assert response.status_code == 404


def test_delete_bookmark(client):
    create_response = client.post("/bookmarks", json={"url": "https://example.com", "title": "Example"})
    bm_id = create_response.json()["id"]
    response = client.delete(f"/bookmarks/{bm_id}")
    assert response.json() == {"deleted": bm_id}
    follow_up = client.get(f"/bookmarks/{bm_id}")
    assert follow_up.status_code == 404


def test_delete_not_found(client):
    response = client.delete("/bookmarks/999")
    assert response.status_code == 404
