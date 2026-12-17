"""One disposable, sealed-seed Quick Edit and one native control decision.

The debug binary creates the only Git project. Never accepts a checkout path,
a task id, a git revision, an approval token, or a saved command to replay.
"""
import argparse
from contextlib import closing
import json
import os
from pathlib import Path
import re
import secrets
import sqlite3
import subprocess
import sys

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import receipt as r
from receipt import seed, require, exact, digest, local_file, read, write_new

PREFIX = ("rv-previous", "rv-receipt-hide", "rv-receipt", "rv-receipt-hide",
          "rv-discard", "rv-discard-no")
STEPS = {"Apply": PREFIX + ("rv-merge",), "Discard": PREFIX + ("rv-discard", "rv-discard-yes")}
BROKEN = b"public static class A { public const int Speed = MissingSpeed; }\n"


def hex_id(value, size=64):
    return isinstance(value, str) and len(value) == size and re.fullmatch("[0-9a-f]+", value)


STAGES = ("produce", "correction", "roslyn", "integration", "gates", "target", "proof",
          "history", "compiler-log", "ownership", "revalidate", "ready")
STOPS = frozenset(("new-import changed-import unstable-log missing-log editor-exit compiler-diagnostic "
                   "missing-assembly compiler-identity scripted-prompt verification revisions publish "
                   "candidate-refused roslyn-output roslyn-input timeout local-io other").split())


def check_producer(lines):
    """Report an allowlisted stop rather than a later missing-spent file error."""
    stages = tuple(x.removeprefix("MAGS_QUICK_STAGE ") for x in lines if x.startswith("MAGS_QUICK_STAGE"))
    stops = [x.removeprefix("MAGS_QUICK_STOP ") for x in lines if x.startswith("MAGS_QUICK_STOP")]
    require(stages == STAGES[:len(stages)] and len(stops) <= 1 and all(s in STOPS for s in stops),
            "Invalid Quick Edit producer diagnostics")
    if stops or "MAGS_CHECK_FAILED active Quick Edit producer" in lines:
        stage = stages[-1] if stages else "unknown"
        code = stops[0] if stops else "unclassified"
        raise ValueError(f"Producer stopped at {stage}, {code}")
    require(not stages or stages == STAGES, "Incomplete Quick Edit producer diagnostics")


def checks(lines, run, ticket):
    check_producer(lines)
    require(not any(x in line for line in lines for x in (
        "MAGS_CHECK_FAILED", "panicked at", "MAGS_QUICK_COMPILE", "MAGS_QUICK_ARCHIVE",
        "MAGS_ARCHIVE_", "MAGS_SAMPLE_", "MAGS_CHECK_REVIEW")), "Mixed or failed evidence")
    events = []
    for line in lines:
        if line.startswith(("MAGS_UNITY_COMPILER ", "MAGS_ACTIVE_")):
            key, value = line.split(" ", 1)
            events.append((key, value if key in ("MAGS_ACTIVE_CLICK", "MAGS_ACTIVE_EXPECT")
                           else json.loads(value)))
    steps = STEPS[run["decision"]]
    expected = ["MAGS_UNITY_COMPILER"]*2 + ["MAGS_ACTIVE_OPEN"]
    expected += ["MAGS_ACTIVE_EXPECT", "MAGS_ACTIVE_REVIEW", "MAGS_ACTIVE_CLICK"]*len(steps)
    require([key for key, _ in events] == expected + ["MAGS_ACTIVE_RESULT"],
            "Unexpected attempt count or sequence")
    payloads = [value for _, value in events]
    failed, passed, shown = payloads[:3]
    require(set(shown) == set("ticket base head id generation checked diff editor log failed failedLog".split())
            and shown["ticket"] == ticket and shown["editor"] == seed.EDITOR_SHA
            and re.fullmatch(r"idea-0001-[a-z0-9-]+", shown["id"])
            and all(type(shown[key]) is int and shown[key] > 0 for key in ("generation", "checked")),
            "Unbound active review")
    base, head, old = shown["base"], shown["head"], shown["failed"]
    require(len({base, head, old}) == 3 and all(hex_id(v, 40) for v in (base, head, old))
            and shown["diff"]["base"] == base and shown["diff"]["head"] == head,
            "Review does not match the checked candidate")
    r.validate_diff(shown["diff"])
    require(shown["log"] != shown["failedLog"], "Reused log")
    for actual, result, key in [(failed, "CS0103", "failedLog"), (passed, "Passed", "log")]:
        require(hex_id(shown[key]) and exact(actual, dict(seed=run["seal"], editor=seed.EDITOR_SHA,
                result=result, log=shown[key])), "Missing failed then corrected Editor compiles")
    for i, step in enumerate(steps):
        intent, row, click = payloads[3+3*i:6+3*i]
        expanded, confirm = i in (1, 3), i in (5, 7)
        painted = {} if confirm else {"rv-previous": "Earlier failure · CS0103", "rv-receipt": "Compile passed"}
        if expanded:
            painted.update({"receipt-project": base, "receipt-head": head, "receipt-failed": old,
                            "receipt-editor": seed.EDITOR_SHA, "receipt-log": shown["log"],
                            "receipt-failed-log": shown["failedLog"]})
        require(intent == click == step and exact(row, dict(i=i, step=step, ticket=ticket,
                generation=shown["generation"], selected=expanded, confirm=confirm, painted=painted)),
                "Review did not paint the expected controls or digests")
    result = payloads[-1]
    discarded, merge = run["decision"] == "Discard", result["merge"]
    require((merge is None if discarded else hex_id(merge, 40) and merge not in (head, base, old))
            and exact(result, dict(ticket=ticket, id=shown["id"], base=base, head=head,
                                   merge=merge, discarded=discarded, decisions=1)),
            "Unexpected or ambiguous decision receipt")
    return shown, result


def verify_db(root, shown, result):
    studio = root / ".gamedev-studio"
    db = studio / "studio.db"
    require(db.resolve(strict=True) == db and db.is_file(), "Unexpected DB")
    idea = shown["id"]
    with closing(sqlite3.connect(db.as_uri()+"?mode=ro", uri=True)) as con:
        con.execute("PRAGMA trusted_schema=OFF")
        con.execute("PRAGMA query_only=ON")
        gate = "rejected" if result["discarded"] else "approved"
        require(con.execute("SELECT id, gate FROM ideas").fetchall() == [(idea, gate)]
                and con.execute("SELECT idea_id,task_id,role,status FROM tasks").fetchall()
                == [(idea, "quick-edit", "unity-systems", "done")]
                and con.execute("SELECT count(*) FROM review_items").fetchone() == (0,),
                "Unexpected role, gate, asset review or additional task")
        require(con.execute("SELECT count(*) FROM checkpoints WHERE idea_id=? AND task_id=? AND commit_oid=?",
                            (idea, "quick-edit", shown["failed"])).fetchone()[0] >= 1,
                "Missing failed task checkpoint")
        meta = dict(con.execute("SELECT key,value FROM meta"))
    decisions = {k for k in meta if k.startswith(("discarded:", "main-merge:"))}
    require(decisions == {("discarded:" if result["discarded"] else "main-merge:")+idea}
            and meta["quick-edit:"+idea] == "1" and meta["merge-done:"+idea] == str(shown["checked"])
            and not any(key.startswith(("merge-recheck:", "merge-blocked:", "blueprint-flight:")) for key in meta),
            "Missing, duplicate or incomplete decision")
    if result["discarded"]:
        require(int(meta["discarded:"+idea]) >= shown["checked"], "Stale discard receipt")
    else:
        require(json.loads(meta["main-merge:"+idea])["commit"] == result["merge"], "Mismatched saved merge")
    stored = meta["verified-v1:"+idea]
    proof = json.loads(stored)
    run, = proof["runs"]
    failure = json.loads(meta["quick-compile-failure-v1:"+idea])
    require(proof["head"] == proof["inputs"]["green"] == shown["head"]
            and proof["inputs"]["base"] == shown["base"] and proof["inputs"]["branch"] == "main"
            and proof["checked"] == shown["checked"] and hex_id(proof["tree"], 40) and proof["checks"]
            and run["stage"] == "Compile" and run["result"] == "Passed" and run["xml"] is None
            and failure["idea"] == idea and 0 < failure["at"] < shown["checked"], "Invalid stored proof")
    for row, rev, log in ((failure, "failed", "failedLog"), (run, "head", "log")):
        require(row["head"] == shown[rev] and row["editor"] == seed.EDITOR_SHA
                and row["log"] == shown[log] and re.fullmatch("run-[A-Za-z0-9]{1,64}",row["archive"]),
                "Wrong compiler or archived revision")
        path = studio / "verification" / row["head"] / row["archive"] / "Compile.log"
        require(path.resolve(strict=True) == path, "Linked compile evidence")
        data = read(path, 16 << 20)
        require(digest(data) == row["log"] and str(seed.EDITOR).encode() in data
                and seed.VERSION.encode() in data, "Unverified Editor log bytes")
        if row is failure:
            require(any(seed.CODE.encode() in line and b"error CS0103" in line and b"MissingSpeed" in line
                        for line in data.splitlines()), "Wrong original failure")
        else:
            require(b"error CS" not in data and any(b"Csc " in line and b"/Assembly-CSharp.dll" in line
                        for line in data.splitlines()), "No successful Assembly-CSharp run")
    return proof["tree"], digest(stored.encode())


def verify_git(root, shown, result, tree, env):
    def git(*args):
        return subprocess.check_output(["/usr/bin/git","--no-optional-locks","-c","core.fsmonitor=false",
                       *args],env=env, cwd=root, timeout=20, stderr=subprocess.DEVNULL)

    require(root.resolve(strict=True) == root and (root / ".git").lstat()
            and (root / ".git").resolve(strict=True) == root / ".git"
            and (root / ".git").is_dir(), "Linked or foreign fixture")
    base, head, old = shown["base"], shown["head"], shown["failed"]
    for commit, content in ((base,r.BEFORE), (old,BROKEN), (head,r.AFTER)):
        require(git("cat-file","blob",commit+":"+seed.CODE) == content, "Wrong Git source bytes")
    require(git("rev-parse",head+"^{tree}").decode().strip() == tree
            and git("diff-tree","--no-ext-diff","--no-textconv","--no-renames","--name-only","-r",base,head)
                == (seed.CODE+"\n").encode() and git("symbolic-ref","HEAD") == b"refs/heads/main\n"
            and not git("remote"), "Unexpected candidate scope")
    main = git("rev-parse","HEAD").decode().strip()
    if result["discarded"]:
        require(main == base and read(root / seed.CODE) == r.BEFORE
                and git("for-each-ref","--format=%(refname)","refs/heads") == b"refs/heads/main\n"
                and not list((root / "worktrees").glob("*"))
                and not list((root / ".git/worktrees").glob("*")),
                "Discard changed the original or retained a branch or checkout")
    else:
        require(main == result["merge"] and read(root / seed.CODE) == r.AFTER
                and git("show","-s","--format=%P %T",main).decode().split() == [base,head,tree],
                "Apply did not merge exactly the reviewed tree and parents")
    expected = r.BEFORE if result["discarded"] else r.AFTER
    require(git("ls-files","--stage","--",seed.CODE).decode().split() ==
            ["100644",r.blob(expected),"0",seed.CODE], "Unexpected index bytes or unresolved stages")
    return main


def verify_folder(out, q, seal, desktop, decision):
    r.private(out)
    lab = out/"Lab"
    library = lab/"Library"
    r.private(lab)
    r.private(library)
    require(local_file(out/"exit",8) == b"0\n" and local_file(lab/".mags-disposable",1) == b"",
            "Incomplete active pilot")
    raw = local_file(library/"QuickActive.json",2048)
    ticket = digest(raw)
    run = json.loads(raw)
    require(hex_id(run["nonce"]) and exact(run,dict(format="mags-active-quick-v1",nonce=run["nonce"],
            desktop=desktop,seal=seal,decision=decision)) and local_file(out/"issued",64) == ticket.encode()
            and local_file(library/"QuickActive.claimed",64)==ticket.encode(), "Unbound fixture ticket")
    data = local_file(out/"input.log",16 << 20)
    lines = data.decode("utf-8","replace").splitlines()
    check_producer(lines)
    spent = library/"QuickActive.spent"
    require(os.path.lexists(spent) and local_file(spent,64)==ticket.encode(), "Unspent or changed fixture ticket")
    shown,result = checks(lines,run,ticket)
    root, = lab.glob("active-*")
    require(root.resolve(strict=True) == root and root.is_dir()
            and read(root/"ProjectSettings/MagsQuickCompile.test")==seed.TAG, "Unexpected fixture project")
    tree,proof = verify_db(root,shown,result)
    main = verify_git(root,shown,result,tree,r.environment(out,out/"tmp"))
    r.seed_identity(q,seal)
    # Check the whole delivered project against the sealed imported seed.
    expected = seed.inputs(q)
    if not result["discarded"]:
        expected[seed.CODE] = digest(r.AFTER)
    got = {}
    for leaf in seed.ROOTS:
        require((root/leaf).resolve(strict=True)==root/leaf, "Replaced fixture inputs")
        for p in (root/leaf).rglob("*"):
            require(not p.is_symlink(), "Linked final source")
            if not p.is_dir():
                got[p.relative_to(root).as_posix()]=digest(read(p))
    require(got==expected,"Unreviewed source change")
    return dict(decision=decision,desktop=desktop,ticket=ticket,seed=seal,editor=seed.EDITOR_SHA,
                proof=proof,trace=digest(data),base=shown["base"],head=shown["head"],tree=tree,
                current=main,failed=shown["failed"],checked=shown["checked"],failedLog=shown["failedLog"],
                log=shown["log"],merge=result["merge"],clicks=list(STEPS[decision]),
                source=got[seed.CODE],scriptedProvider=True,checks=2,decisions=1)


def launch(binary, desktop, q, seal, out, decision):
    require(out.is_absolute() and out.resolve()==out and out.parent.is_dir()
            and q not in out.parents and not os.path.lexists(out), "Fresh canonical output required")
    for p in out.parents:
        require(not any(os.path.lexists(p/entry) for entry in [".git", "ProjectSettings"]),
                "Output must be outside any project")
    seed.check_editor()
    r.check_profile()
    r.seed_identity(q,seal)
    out.mkdir(mode=0o700)
    r.private(out)
    lab = out/"Lab"
    prefs = lab/"Library/Preferences"
    prefs.mkdir(parents=True)
    (lab/"Assets").mkdir()
    (out/"tmp").mkdir()
    write_new(lab/".mags-disposable",b"")
    raw = json.dumps(dict(format="mags-active-quick-v1", nonce=secrets.token_hex(32),
                         desktop=desktop, seal=seal, decision=decision), sort_keys=True).encode()
    ticket = digest(raw)
    write_new(lab/"Library/QuickActive.json", raw)
    write_new(out/"issued",ticket.encode())
    env = r.environment(out,out/"tmp")
    env.update(XDG_CONFIG_HOME=str(prefs),APPDATA=str(prefs),MAGS_EDITOR="1",MAGS_CHECK_DRAW="1",
               MAGS_CHECK_INPUT="merge-recheck",MAGS_REVIEW_SCENARIO="active-quick",
               MAGS_EDITOR_LAB=str(lab),MAGS_DISABLE_STREAM="1",MAGS_QUICK_ACTIVE_TICKET=ticket,
               MAGS_QUICK_ROSLYN_SDK=str(seed.APP/"Contents/Resources/Scripting/DotNetSdk"),
               MAGS_QUICK_UNITY_SEED=str(q),MAGS_QUICK_UNITY_SEAL=seal)
    require(r.binary_hash(binary)==desktop, "Changed binary")
    r.check_profile()
    with (out/"input.log").open("xb") as log:
        status = subprocess.run(["/usr/bin/sandbox-exec","-f",r.PROFILE,binary],cwd=out,env=env,
                stdin=subprocess.DEVNULL,stdout=log,stderr=subprocess.STDOUT,timeout=1390)
    write_new(out/"exit",(str(status.returncode)+"\n").encode())
    require(status.returncode==0 and desktop==r.binary_hash(binary), "Desktop failed or changed")


def main():
    os.umask(0o077)
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command",required=True)
    for mode in ("run","verify"):
        cmd = sub.add_parser(mode)
        cmd.add_argument("--binary", type=Path, required=True)
        cmd.add_argument("--seed", type=Path, required=True)
        cmd.add_argument("--seal", required=True)
        cmd.add_argument("--out", type=Path, required=True)
        cmd.add_argument("--allow-disposable-decision" if mode=="run" else "--decision",
                         dest="decision", choices=list(STEPS), required=True)
    a = parser.parse_args()
    try:
        desktop = r.binary_hash(a.binary)
        r.seed_identity(a.seed,a.seal)
        if a.command=="run":
            launch(a.binary,desktop,a.seed,a.seal,a.out,a.decision)
        evidence = verify_folder(a.out,a.seed,a.seal,desktop,a.decision)
        if a.command=="run":
            write_new(a.out/"verified.json",(json.dumps(evidence,indent=2)+"\n").encode())
        elif os.path.lexists(a.out/"verified.json"):
            require(exact(evidence,json.loads(local_file(a.out/"verified.json",8192))),"Changed evidence")
        print(json.dumps(evidence,sort_keys=True))
    except (KeyError, IndexError, TypeError, ValueError, OSError, sqlite3.Error, subprocess.SubprocessError) as e:
        # Print only authored assertion text. Never export paths or raw tool logs.
        reason = str(e) if type(e) is ValueError and re.fullmatch("[A-Za-z0-9 ,.-]{1,88}",str(e)) else type(e).__name__
        print("Active receipt proof stopped.",reason,file=sys.stderr)
        return 1
    return 0


if __name__=="__main__":
    raise SystemExit(main())
