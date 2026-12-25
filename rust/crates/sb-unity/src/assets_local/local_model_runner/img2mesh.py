import argparse, sys
p = argparse.ArgumentParser()
p.add_argument("--weights", required=True)
p.add_argument("--image", required=True)
p.add_argument("--out", required=True)
a = p.parse_args()

import torch
from PIL import Image
from tsr.system import TSR

device = "mps" if torch.backends.mps.is_available() else "cpu"
model = TSR.from_pretrained(a.weights, config_name="config.yaml", weight_name="model.ckpt")
model.to(device)

image = Image.open(a.image).convert("RGB")
with torch.no_grad():
    codes = model([image], device=device)
meshes = model.extract_mesh(codes, has_vertex_color=False, resolution=128)
meshes[0].export(a.out)
print("WROTE", a.out)
