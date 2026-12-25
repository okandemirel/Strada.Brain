"""Wheel-only marching_cubes shim (skimage backend), matching the
torchmcubes signature: (density[torch.Tensor, NxNxN], level) -> (verts, faces)."""
import numpy as np
import torch
from skimage.measure import marching_cubes as _sk_mc


def marching_cubes(density, level: float = 0.0):
    arr = density.detach().cpu().numpy() if isinstance(density, torch.Tensor) else np.asarray(density)
    verts, faces, _normals, _values = _sk_mc(arr, level=level)
    device = density.device if isinstance(density, torch.Tensor) else "cpu"
    return (
        torch.from_numpy(verts.astype(np.float32)).to(device),
        torch.from_numpy(faces.astype(np.int64)).to(device),
    )
