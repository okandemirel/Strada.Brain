import argparse, os, sys
p = argparse.ArgumentParser()
p.add_argument("--model", required=True)
p.add_argument("--files", default="")
p.add_argument("--revision", default="")
a = p.parse_args()
rev = a.revision or None

def served(path):
    # <cache>/models--<org>--<name>/snapshots/<commit>[/<file>]
    parts = os.path.normpath(path).split(os.sep)
    for i in range(len(parts) - 3, -1, -1):
        if parts[i].startswith("models--") and parts[i + 1] == "snapshots":
            return parts[i + 2]
    return ""

names = [f for f in a.files.split(",") if f]
if names:
    from huggingface_hub import hf_hub_download
    for name in names:
        path = hf_hub_download(repo_id=a.model, filename=name, revision=rev)
        print("FETCHED", path, flush=True)
        commit = served(path)
        if commit:
            print("REVISION", commit, flush=True)
            rev = commit
else:
    from diffusers import DiffusionPipeline
    path = DiffusionPipeline.download(a.model, revision=rev)
    print("FETCHED", path, flush=True)
    if served(path):
        print("REVISION", served(path), flush=True)
