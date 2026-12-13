"""Finding 227 (0.4.7 item 10), Python surface: sealing on a spec whose
record exists but cannot be read names the record file and the error (the
218 message), never "spec not found", and writes nothing.

Already true through the Python API on 2556863 (the 218 check runs there),
so this is a guard: the CLI and MCP surfaces, which say "spec not found"
today, are tested in crates/writ-cli/tests/refusal_spec_226.rs
and crates/writ-mcp/tests/spec_unreadable_227.rs.
"""
from __future__ import annotations

from pathlib import Path

import pytest
import writ


def _unreadable(tmp_path: Path) -> writ.Repository:
    repo = writ.Repository.init(str(tmp_path))
    (tmp_path / "base.py").write_text("# baseline\n")
    repo.seal(summary="baseline", agent_id="setup", agent_type="agent", status="in-progress")
    repo.add_spec(id="s", title="spec s")
    (tmp_path / ".writ" / "specs" / "s.json").write_text("{not json\n")
    (tmp_path / "base.py").write_text("# baseline\n# more\n")
    return repo


def test_seal_on_an_unreadable_spec_record_names_the_file_and_error(tmp_path):
    repo = _unreadable(tmp_path)
    before = len(repo.log())
    with pytest.raises(Exception) as exc:
        repo.seal(summary="work", agent_id="alpha", agent_type="agent",
                  status="in-progress", spec_id="s")
    msg = str(exc.value)
    assert "spec not found" not in msg, msg
    assert "could not be read" in msg and "s.json" in msg, msg
    assert len(repo.log()) == before, "nothing was written"


@pytest.mark.xfail(strict=True, reason="finding 257: the Python binding seals under a spec id "
                   "with no record, where the CLI refuses with 'spec not found' (0.4.7 item 10, "
                   "Amis); strict, so the marker comes off when it lands")
def test_seal_on_a_missing_spec_says_not_found_like_the_cli(tmp_path):
    """257: an unknown spec_id is refused like the CLI does, and nothing is
    written."""
    repo = writ.Repository.init(str(tmp_path))
    (tmp_path / "base.py").write_text("# baseline\n")
    before = len(repo.log())
    with pytest.raises(Exception) as exc:
        repo.seal(summary="work", agent_id="alpha", agent_type="agent",
                  status="in-progress", spec_id="nosuch")
    assert "not found" in str(exc.value).lower(), str(exc.value)
    assert len(repo.log()) == before, "nothing was written"
