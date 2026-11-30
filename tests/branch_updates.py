import json
import os
import select
from pathlib import Path
import subprocess
import sys
import tempfile

binary = str(Path(sys.argv[1]).resolve())

def run_test(root):
    env = dict(os.environ, HOME=str(root), XDG_CONFIG_HOME=str(root/"config"),
               XDG_DATA_HOME=str(root/"data"), XDG_CACHE_HOME=str(root/"cache"),
               XDG_STATE_HOME=str(root/"state"), KERN_BIN_DIR=str(root/"bin"),
               GIT_CONFIG_NOSYSTEM="1", GIT_CONFIG_GLOBAL="/dev/null")
    repo=root/"publisher"
    repo.mkdir()

    def git(*args):
        return subprocess.check_output(["git","-C",repo,*args],env=env,stderr=subprocess.PIPE,text=True).strip()

    def commit(title):
        git("add",".")
        git("-c","user.name=Test","-c","user.email=test@example.invalid","-c","commit.gpgsign=false","commit","-qm",title)
        return git("rev-parse","HEAD")

    def cli(*args, expected=None):
        cmd=subprocess.run([binary,"--json",*args],env=env,cwd=root,capture_output=True,text=True)
        v=json.loads(cmd.stdout)
        if expected:
            assert not v["ok"] and v["error"]["code"]==expected, (args,v)
            return v
        assert cmd.returncode==0 and v["ok"], (args,v,cmd.stderr)
        result=v["result"]
        return result.get("result",result)

    def script(name,version):
        p=repo/"packages"/name/"run"
        (p.parent/"message").write_text(f"{name}-{version}")
        p.write_text("#!/bin/sh\n" + 'if [ "$1" = "--wait" ]; then printf "ready\\n"; read -r reply; fi\n'
                     + 'cat "$KERN_PACKAGE_DIR/message"\n')
        p.chmod(0o755)

    def run(name):
        return subprocess.check_output([binary,"run",name],env=env,cwd=root,text=True)

    def waiting_child():
        child=subprocess.Popen([binary,"run","test-a","--","--wait"],env=env,cwd=root,
                               stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
        assert select.select([child.stdout],[],[],5)[0]
        assert child.stdout.readline()=="ready\n"
        return child

    def check_waiter(child, expected):
        stdout,stderr=child.communicate("continue\n",timeout=5)
        assert child.returncode==0 and stdout==expected,(stdout,stderr)

    def updates():
        return {x["id"]: x for x in cli("updates")["items"]}

    git("init","-qb","main")
    (repo/"index").mkdir()
    (repo/"registry.toml").write_text('schema=1\n[registry]\nid="bb00aa00-1234-4678-9123-123456789abc"\nname="Fixtures"\n[index]\npath="index"\n')
    for name in ("test-a","test-b"):
        pkg=repo/"packages"/name
        pkg.mkdir(parents=True)
        (pkg/"package.toml").write_text(f"""schema=1
[package]
name="{name}"
version="1.0.0"
description="Synthetic independent-update fixture"
[compatibility]
kern=">=0.1.0"
runtime_api=1
os=["linux"]
architectures=["any"]
[runtime]
default_command="{name}"
[[commands]]
name="{name}"
entrypoint="run"
""")
        script(name,1)
        (repo/"index"/(name+".toml")).write_text(f"""schema=1
[package]
name="{name}"
path="packages/{name}"
description="Synthetic fixture"
[tracking]
default="branch"
branches=["main"]
default_branch="main"
""")
    c1=commit("C1")
    for name in ("test-a","test-b"):
        git("tag",name+"/v1.0.0",c1)
        with (repo/"index"/(name+".toml")).open("a") as f:
            f.write(f"""
[[releases]]
version="1.0.0"
tag="{name}/v1.0.0"
commit="{c1}"
path="packages/{name}"
git_source=true
kern=">=0.1.0"
runtime_api=1
platforms=["any-linux"]
""")
    initial=commit("publish two releases")
    cli("repo","add","fixtures",str(repo),"--auth","local","--trust","--yes")
    for n in ("test-a","test-b"):
        cli("install","fixtures/"+n,"--branch","main","--yes")
    script("test-a",2)
    c2=commit("only A changes")
    cli("repo","refresh","fixtures","--yes")
    u=updates()
    assert u["fixtures/test-a"]["update_available"] and not u["fixtures/test-b"]["update_available"],u
    info=cli("info","test-b")
    assert info["last_observed_commit"]==c2 and info["commit"]==initial,info
    script("test-b",2)
    c3=commit("only B changes")
    with waiting_child() as child:
        cli("update","test-a","--yes")
        check_waiter(child,"test-a-1")
    assert run("test-a")=="test-a-2" and run("test-b")=="test-b-1"
    cli("pin","test-b","--yes")
    cli("update","--all","--yes")
    assert run("test-b")=="test-b-1"
    cli("unpin","test-b","--yes")
    cli("update","test-b","--yes")
    assert run("test-b")=="test-b-2"
    cli("rollback","test-b","--yes")
    assert run("test-b")=="test-b-1" and cli("info","test-b")["pinned"]
    cli("unpin","test-b","--yes")
    cli("track","test-b","--version","1.0.0","--yes")
    rev_b=cli("info","test-b")["revision"]
    script("test-a",3)
    script("test-b",3)
    commit("both change")
    cli("update","--all","--yes")
    assert run("test-a")=="test-a-3" and cli("info","test-b")["revision"]==rev_b
    (repo/"README").write_text("root-only")
    commit("root changes")
    cli("repo","refresh","fixtures","--yes")
    assert not updates()["fixtures/test-a"]["update_available"]
    git("reset","--hard",c3)
    cli("update","test-a","--yes",expected="BRANCH_REWIND")
    assert run("test-a")=="test-a-3"
    cli("update","test-a","--yes","--allow-rewind")
    assert run("test-a")=="test-a-2" and run("test-b")=="test-b-1"

    # Neither an incompatible destination nor a missing live branch may
    # switch policy, fall back to another branch, or remove a local revision.
    old_b=cli("info","test-b")
    manifest=repo/"packages/test-b/package.toml"
    original=manifest.read_text()
    manifest.write_text(original.replace(">=0.1.0",">=100.0.0"))
    commit("incompatible B")
    cli("repo","refresh","fixtures","--yes")
    cli("track","test-b","--branch","main","--yes",expected="INCOMPATIBLE")
    current_b=cli("info","test-b")
    assert current_b["revision"]==old_b["revision"] and current_b["policy"]==old_b["policy"]
    manifest.write_text(original)
    index_a=repo/"index/test-a.toml"
    index_a.write_text(index_a.read_text().replace('branches=["main"]','branches=["main","side"]'))
    commit("add side branch to the allowlist")
    git("branch","side")
    cli("repo","refresh","fixtures","--yes")
    cli("track","test-a","--branch","side","--yes")
    git("branch","-D","side")
    cli("update","test-a","--yes",expected="BRANCH_MISSING")
    assert run("test-a")=="test-a-2"
    cli("track","test-a","--branch","main","--yes")
    git("mv","packages/test-a","packages/renamed-a")
    index_a.write_text(index_a.read_text().replace('path="packages/test-a"','path="packages/renamed-a"',1))
    commit("migrate branch package path")
    cli("update","test-a","--yes",expected="PATH_MIGRATION_REQUIRED")
    assert run("test-a")=="test-a-2"
    with waiting_child() as child:
        cli("uninstall","test-a","--purge","--confirm-purge","--yes",expected="BUSY")
        cli("uninstall","test-a","--yes")
        cli("gc","--yes")
        check_waiter(child,"test-a-2")
    cli("gc","--yes")

    # An independent source with the same package names must be disambiguated
    # for discovery. Local runs still resolve against active installations.
    original_repo=repo
    duplicate=root/"second-source"
    subprocess.run(["git","clone","-q",repo,duplicate],env=env,check=True)
    repo=duplicate
    registry=repo/"registry.toml"
    registry.write_text(registry.read_text().replace("bb00aa00-1234-4678-9123-123456789abc",
                                                    "cc00aa00-1234-4678-9123-123456789abc"))
    commit("independent registry identity")
    cli("repo","add","other",str(repo),"--auth","local","--yes","--trust")
    cli("install","test-b","--yes",expected="AMBIGUOUS_PACKAGE")
    assert run("test-b")=="test-b-1"
    cli("repo","rename","fixtures","lab","--yes")
    assert run("lab/test-b")=="test-b-1"
    cli("repo","disable","lab","--yes")
    assert run("lab/test-b")=="test-b-1"
    cli("update","lab/test-b","--yes",expected="REPOSITORY_DISABLED")
    cli("repo","remove","lab","--yes")
    assert run("lab/test-b")=="test-b-1"
    cli("repo","add","restored",str(original_repo),"--auth","local","--yes","--trust")
    assert run("restored/test-b")=="test-b-1"

with tempfile.TemporaryDirectory(prefix="kern-branch-") as temp:
    run_test(Path(temp))
