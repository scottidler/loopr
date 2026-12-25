from fastapi import FastAPI, HTTPException
from pydantic import BaseModel
from typing import Optional

app = FastAPI()

# In-memory store for bookmarks
_bookmarks: dict = {}
_next_id: int = 1


class BookmarkCreate(BaseModel):
    title: str
    url: str
    tags: Optional[str] = ""


class BookmarkUpdate(BaseModel):
    title: Optional[str] = None
    url: Optional[str] = None
    tags: Optional[str] = None


@app.get("/health")
def health():
    return {"status": "ok"}


@app.post("/bookmarks", status_code=201)
def create_bookmark(bookmark: BookmarkCreate):
    global _next_id
    bm_id = _next_id
    _next_id += 1
    record = {
        "id": bm_id,
        "title": bookmark.title,
        "url": bookmark.url,
        "tags": bookmark.tags if bookmark.tags is not None else "",
    }
    _bookmarks[bm_id] = record
    return record


@app.get("/bookmarks")
def list_bookmarks():
    return list(_bookmarks.values())


@app.get("/bookmarks/{bookmark_id}")
def get_bookmark(bookmark_id: int):
    if bookmark_id not in _bookmarks:
        raise HTTPException(status_code=404, detail="Bookmark not found")
    return _bookmarks[bookmark_id]


@app.put("/bookmarks/{bookmark_id}")
def update_bookmark(bookmark_id: int, update: BookmarkUpdate):
    if bookmark_id not in _bookmarks:
        raise HTTPException(status_code=404, detail="Bookmark not found")
    record = _bookmarks[bookmark_id]
    if update.title is not None:
        record["title"] = update.title
    if update.url is not None:
        record["url"] = update.url
    if update.tags is not None:
        record["tags"] = update.tags
    return record


@app.delete("/bookmarks/{bookmark_id}")
def delete_bookmark(bookmark_id: int):
    if bookmark_id not in _bookmarks:
        raise HTTPException(status_code=404, detail="Bookmark not found")
    del _bookmarks[bookmark_id]
    return {"deleted": bookmark_id}
