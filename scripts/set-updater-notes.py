import json
import pathlib
import sys


def set_notes(release_path: pathlib.Path, updater_path: pathlib.Path) -> None:
    release = json.loads(release_path.read_text(encoding="utf-8"))
    updater = json.loads(updater_path.read_text(encoding="utf-8"))
    version = updater.get("version")
    if not isinstance(version, str) or release.get("tag_name") != f"v{version}":
        raise ValueError("Updater version does not match the release tag")
    body = release.get("body")
    if not isinstance(body, str) or not body.strip():
        raise ValueError("Release body is empty")
    updater["notes"] = body
    updater_path.write_text(json.dumps(updater, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


if __name__ == "__main__":
    set_notes(*(pathlib.Path(argument) for argument in sys.argv[1:]))
