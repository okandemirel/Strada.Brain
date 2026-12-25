import argparse, sys
p = argparse.ArgumentParser()
p.add_argument("--model", required=True)
p.add_argument("--family", default="sd15", choices=["sd15", "sdxl", "flux"])
p.add_argument("--prompt", default="")
p.add_argument("--negative", default="")
p.add_argument("--out", default="")
p.add_argument("--jobs", default="")
p.add_argument("--steps", type=int, default=0)
p.add_argument("--size", type=int, default=512)
p.add_argument("--rmbg", type=int, default=0)
p.add_argument("--seed", type=int, default=-1)
p.add_argument("--revision", default="")
a = p.parse_args()
# The revision the install fetched, when the catalog pins one: loading "main"
# instead would draw with weights nobody verified.
rev = a.revision or None
# One pipeline load for many prompts: --jobs names a JSON list of
# {"prompt","negative","out"}. Loading SD1.5 costs ~10 s per process; a
# sprint that needs two hundred sprites pays it once, not two hundred times.
import json
jobs = json.load(open(a.jobs)) if a.jobs else [{"prompt": a.prompt, "negative": a.negative, "out": a.out, "seed": a.seed}]
if not jobs or any(not j.get("prompt") or not j.get("out") for j in jobs):
    sys.exit("txt2img: every job needs a prompt and an out path")

import torch
device = "mps" if torch.backends.mps.is_available() else "cpu"
# fp16 on MPS is the classic black-image NaN trap for SD1.5/SDXL (measured
# live: a full-black output). fp32 on MPS is correct and cheap enough at
# 512²; FLUX is the exception — it is built for bfloat16.
if a.family == "flux":
    from diffusers import FluxPipeline
    pipe = FluxPipeline.from_pretrained(a.model, revision=rev, torch_dtype=torch.bfloat16)
    steps = a.steps or 4
elif a.family == "sdxl":
    from diffusers import StableDiffusionXLPipeline
    pipe = StableDiffusionXLPipeline.from_pretrained(a.model, revision=rev, torch_dtype=torch.float32)
    steps = a.steps or 25
else:
    from diffusers import StableDiffusionPipeline
    pipe = StableDiffusionPipeline.from_pretrained(a.model, revision=rev, torch_dtype=torch.float32)
    steps = a.steps or 20

pipe = pipe.to(device)
if device == "mps":
    pipe.enable_attention_slicing()

for job in jobs:
    # A seed makes a retry a different draw, and the same seed the same bytes.
    seed = int(job.get("seed", -1) if job.get("seed") is not None else -1)
    gen = torch.Generator(device="cpu").manual_seed(seed) if seed >= 0 else None
    image = pipe(prompt=job["prompt"], negative_prompt=job.get("negative") or None,
                 num_inference_steps=steps, height=a.size, width=a.size, generator=gen).images[0]
    if a.rmbg:
        # Game sprites need transparency, not a model-guessed background. rembg
        # (already in the venv for TripoSR) cuts the subject out; without this,
        # "plain white background" in the prompt is a coin flip the model loses.
        from rembg import remove
        cut = remove(image)
        # Measured: when the model paints the background in the subject's own
        # colour, rembg can remove the subject with it and leave only alpha
        # specks. A cut-out that kept under 3% of the pixels is not a sprite;
        # the raw draw with its background is, and says so.
        try:
            alpha = cut.getchannel("A")
            opaque = sum(1 for v in alpha.getdata() if v > 32)
            coverage = opaque / float(alpha.width * alpha.height)
        except Exception:
            coverage = 1.0
        if coverage < 0.03:
            image = image.convert("RGBA")
            image.save(job["out"])
            print("KEPT-BG", job["out"], "coverage=%.3f" % coverage, flush=True)
            continue
        image = cut
    image.save(job["out"])
    print("WROTE", job["out"], flush=True)
