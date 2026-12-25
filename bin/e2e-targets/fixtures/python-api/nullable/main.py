from typing import Optional

from fastapi import FastAPI, HTTPException
from pydantic import BaseModel

from database import (
    get_db_path,
    create_bookmark,
    list_bookmarks,
    get_bookmark,
    update_bookmark,
    delete_bookmark,
)

app = FastAPI()


class BookmarkCreate(BaseModel):
    title: str
    url: str
    tags: Optional[str] = None


class BookmarkUpdate(BaseModel):
    title: Optional[str] = None
    url: Optional[str] = None
    tags: Optional[str] = None


@app.get("/health")
def health():
    return {"status": "ok"}


@app.post("/bookmarks", status_code=201)
def create(bookmark: BookmarkCreate):
    db_path = get_db_path()
    return create_bookmark(db_path, bookmark.title, bookmark.url, bookmark.tags)


@app.get("/bookmarks")
def list_all():
    db_path = get_db_path()
    return list_bookmarks(db_path)


@app.get("/bookmarks/{bookmark_id}")
def get_one(bookmark_id: int):
    db_path = get_db_path()
    result = get_bookmark(db_path, bookmark_id)
    if result is None:
        raise HTTPException(status_code=404, detail="Bookmark not found")
    return result


@app.put("/bookmarks/{bookmark_id}")
def update_one(bookmark_id: int, bookmark: BookmarkUpdate):
    db_path = get_db_path()
    result = update_bookmark(db_path, bookmark_id, bookmark.title, bookmark.url, bookmark.tags)
    if result is None:
        raise HTTPException(status_code=404, detail="Bookmark not found")
    return result


@app.delete("/bookmarks/{bookmark_id}")
def delete_one(bookmark_id: int):
    db_path = get_db_path()
    success = delete_bookmark(db_path, bookmark_id)
    if not success:
        raise HTTPException(status_code=404, detail="Bookmark not found")
    return {"deleted": bookmark_id}
