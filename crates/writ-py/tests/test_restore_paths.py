"""Finding 244 (0.4.7 item 3): ``Repository.restore(seal_id, paths=...)``
restores only the named files from one seal and leaves the index, HEAD and
every other file as they are; plain ``restore`` is unchanged."""

import pytest
import writ


def _seal(repo, summary):
    return repo.seal(
        summary=summary, agent_id="tester", agent_type="agent", status="in-progress"
    )


@pytest.fixture
def two_seals(tmp_path):
    """First seal holds a.py and b.py at v1; the second has both at v2.
    Then the working tree changes both again and adds an untracked file."""
    repo = writ.Repository.init(str(tmp_path))
    (tmp_path / "a.py").write_text("a v1\n")
    (tmp_path / "b.py").write_text("b v1\n")
    first = _seal(repo, "v1")
    (tmp_path / "a.py").write_text("a v2\n")
    (tmp_path / "b.py").write_text("b v2\n")
    second = _seal(repo, "v2")
    (tmp_path / "a.py").write_text("a working\n")
    (tmp_path / "b.py").write_text("b working\n")
    (tmp_path / "mine.py").write_text("my own work\n")
    return repo, tmp_path, first["id"], second["id"]


def test_restore_named_path_only(two_seals):
    repo, root, first, second = two_seals
    result = repo.restore(first[:12], paths=["a.py"])
    assert (root / "a.py").read_text() == "a v1\n"
    assert (root / "b.py").read_text() == "b working\n"
    assert (root / "mine.py").read_text() == "my own work\n"
    assert result["modified"] == ["a.py"]
    assert result["seal_id"] == first
    # Not a seal, and HEAD does not move.
    assert repo.log()[0]["id"] == second


def test_restore_several_paths(two_seals):
    repo, root, first, _ = two_seals
    repo.restore(first, paths=["a.py", "b.py"])
    assert (root / "a.py").read_text() == "a v1\n"
    assert (root / "b.py").read_text() == "b v1\n"
    assert (root / "mine.py").read_text() == "my own work\n"


def test_path_not_in_seal_names_it_and_writes_nothing(two_seals):
    repo, root, first, _ = two_seals
    with pytest.raises(Exception) as err:
        repo.restore(first, paths=["a.py", "missing.py"])
    assert "missing.py" in str(err.value)
    assert "nothing was restored" in str(err.value)
    assert (root / "a.py").read_text() == "a working\n", "checked before any write"


def test_plain_restore_unchanged(two_seals):
    repo, root, first, _ = two_seals
    repo.restore(first)
    assert (root / "a.py").read_text() == "a v1\n"
    assert (root / "b.py").read_text() == "b v1\n"
    assert repo.log()[0]["id"] == first


@pytest.mark.parametrize("empty", [[], [""], ["  "]])
def test_empty_paths_is_an_error_naming_both_ways_out(two_seals, empty):
    repo, root, first, _ = two_seals
    with pytest.raises(Exception) as err:
        repo.restore(first, paths=empty)
    assert (
        "paths is empty: name the files to restore, or leave paths out to restore the whole seal"
        in str(err.value)
    )
    assert (root / "a.py").read_text() == "a working\n"
    assert (root / "b.py").read_text() == "b working\n"
