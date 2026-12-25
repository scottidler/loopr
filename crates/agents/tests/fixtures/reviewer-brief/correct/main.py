import database
from fastapi import FastAPI, HTTPException
from pydantic import BaseModel

app = FastAPI()


class BookmarkCreate(BaseModel):
    title: str
    url: str
    tags: str = ""


class BookmarkUpdate(BaseModel):
    title: str | None = None
    url: str | None = None
    tags: str | None = None


def _found(result):
    if not result:
        raise HTTPException(status_code=404, detail="Not found")
    return result


@app.get("/health")
def health():
    return {"status": "ok"}


@app.post("/bookmarks", status_code=201)
def create_bookmark(body: BookmarkCreate):
    return database.create_bookmark(database.get_db_path(), body.title, body.url, body.tags)


@app.get("/bookmarks")
def list_bookmarks():
    return database.list_bookmarks(database.get_db_path())


@app.get("/bookmarks/{id}")
def get_bookmark(id: int):
    return _found(database.get_bookmark(database.get_db_path(), id))


@app.put("/bookmarks/{id}")
def update_bookmark(id: int, body: BookmarkUpdate):
    return _found(database.update_bookmark(database.get_db_path(), id, body.title, body.url, body.tags))


@app.delete("/bookmarks/{id}")
def delete_bookmark(id: int):
    _found(database.delete_bookmark(database.get_db_path(), id))
    return {"deleted": id}


if __name__ == "__main__":
    import uvicorn

    uvicorn.run(app, host="0.0.0.0", port=8000)
