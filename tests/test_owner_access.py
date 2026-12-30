import json

import pytest

from jarvis_local import access, gate, paths

FIRST = "S-1-5-21-111-222-333-1001"
OTHER = "S-1-5-21-444-555-666-1001"


@pytest.fixture
def owner_dir(tmp_path, monkeypatch):
    folder = tmp_path / "owner"
    monkeypatch.setattr(access, "PROFILE_DIR", folder)
    monkeypatch.setattr(access, "PROFILE_PATH", folder / "profile.dpapi")
    monkeypatch.setattr(access, "OWNER_PATH", folder / "owner.json")
    monkeypatch.setattr(access, "current_sid", lambda: FIRST)
    return folder


def voice(g):
    return g.allow_interactive(source="voice", text="который час", audio=None, utterance_id="1")


def test_first_user_becomes_owner(owner_dir, monkeypatch):
    a = access.AccessControl()
    assert a.owner_sid_ok()
    assert json.loads((owner_dir / "owner.json").read_text("utf-8"))["sid"] == FIRST
    monkeypatch.setattr(access, "current_sid", lambda: OTHER)
    b = access.AccessControl()
    assert not b.owner_sid_ok()
    assert b.status() == "Заблокировано"
    with pytest.raises(PermissionError):
        b.save_profile({"sid": OTHER, "embedding": [1.0]})


def test_voice_works_without_enrollment(owner_dir):
    g = gate.RequestGate()
    assert g.access.status() == access.STATUS_NO_VOICE
    assert voice(g)["ok"]
    text = g.allow_interactive(source="text", text="который час", audio=None, utterance_id="2", system_ok=True)
    assert text["ok"]


def test_enrolled_voice_is_verified(owner_dir, monkeypatch):
    g = gate.RequestGate()
    g.access.save_profile({"sid": FIRST, "embedding": [1.0], "threshold": 0.45})
    monkeypatch.setattr(g.speaker, "verify", lambda audio, profile: {"ok": False, "reason": "reject"})
    assert g.access.status() == "ожидание"
    assert not voice(g)["ok"]


def test_existing_profile_defines_owner(owner_dir):
    owner_dir.mkdir()
    (owner_dir / "profile.dpapi").write_bytes(access.protect(json.dumps({"sid": OTHER, "embedding": [1.0]}).encode()))
    a = access.AccessControl()
    assert a.owner_sid == OTHER
    assert not a.owner_sid_ok()


def test_unreadable_records_fail_closed(owner_dir):
    owner_dir.mkdir()
    (owner_dir / "profile.dpapi").write_bytes(b"broken")
    assert not access.AccessControl().owner_sid_ok()
    assert not (owner_dir / "owner.json").exists()
    (owner_dir / "profile.dpapi").unlink()
    (owner_dir / "owner.json").write_text("{", "utf-8")
    assert not access.AccessControl().owner_sid_ok()


def test_root_from_location_and_env(tmp_path, monkeypatch):
    monkeypatch.delenv("JARVIS_ROOT", raising=False)
    assert (paths.project_root() / "manifest.json").is_file()
    monkeypatch.setenv("JARVIS_ROOT", str(tmp_path))
    assert paths.project_root() == tmp_path
    assert paths.resolve_path("documents") == paths.ROOT / "documents"
    assert paths.resolve_path(str(tmp_path)) == tmp_path
