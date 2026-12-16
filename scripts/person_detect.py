#!/usr/bin/env python3
"""VaM Manager local person detector.

Pipeline:
  1. YOLO person + face detector finds every visible person.
  2. Each person is matched to the most likely face inside their body box.
  3. MiVOLO v2 predicts age and gender from the face/body crops.
  4. Results are aggregated into male/female/total counts.

The script deliberately keeps all third-party imports lazy so the Rust side can
run `--check` even when the optional model environment is not installed yet.
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import os
import sys
import traceback
from pathlib import Path
from typing import Any


REQUIRED_MODULES = ("torch", "torchvision", "ultralytics", "transformers", "cv2", "numpy", "PIL")


def module_status() -> dict[str, Any]:
    modules = {name: bool(importlib.util.find_spec(name)) for name in REQUIRED_MODULES}
    missing = [name for name, found in modules.items() if not found]
    return {
        "ok": not missing,
        "modules": modules,
        "missing": missing,
        "python": sys.executable,
        "version": sys.version.split()[0],
    }


def normalize_gender(value: Any, index: int | None = None) -> str:
    text = str(value).strip().lower()
    if any(token in text for token in ("female", "woman", "girl", "女")):
        return "female"
    if any(token in text for token in ("male", "man", "boy", "男")):
        return "male"
    # Some remote-code configs expose labels as plain "0"/"1". MiVOLO's
    # published config uses male=0, female=1, so keep that as a safe fallback.
    if index == 0:
        return "male"
    if index == 1:
        return "female"
    return "unknown"


def crop_with_padding(image: Any, box: list[float], pad_ratio: float) -> Any:
    height, width = image.shape[:2]
    x1, y1, x2, y2 = box
    bw = max(1.0, x2 - x1)
    bh = max(1.0, y2 - y1)
    px = bw * pad_ratio
    py = bh * pad_ratio
    left = max(0, int(round(x1 - px)))
    top = max(0, int(round(y1 - py)))
    right = min(width, int(round(x2 + px)))
    bottom = min(height, int(round(y2 + py)))
    if right <= left or bottom <= top:
        return None
    return image[top:bottom, left:right]


def center_distance(person_box: list[float], face_box: list[float]) -> float:
    px1, py1, px2, py2 = person_box
    fx1, fy1, fx2, fy2 = face_box
    pcx, pcy = (px1 + px2) / 2.0, (py1 + py2) / 2.0
    fcx, fcy = (fx1 + fx2) / 2.0, (fy1 + fy2) / 2.0
    pw, ph = max(1.0, px2 - px1), max(1.0, py2 - py1)
    return ((fcx - pcx) / pw) ** 2 + ((fcy - pcy) / ph) ** 2


def face_inside_person(person_box: list[float], face_box: list[float]) -> bool:
    px1, py1, px2, py2 = person_box
    fx1, fy1, fx2, fy2 = face_box
    fcx, fcy = (fx1 + fx2) / 2.0, (fy1 + fy2) / 2.0
    return px1 <= fcx <= px2 and py1 <= fcy <= py2


def match_face(person_box: list[float], faces: list[dict[str, Any]]) -> dict[str, Any] | None:
    if not faces:
        return None
    inside = [face for face in faces if face_inside_person(person_box, face["box"])]
    pool = inside or faces
    return min(
        pool,
        key=lambda face: center_distance(person_box, face["box"]) - float(face["confidence"]) * 0.15,
    )


def label_for_gender(config: Any, index: int) -> str:
    mapping = getattr(config, "gender_id2label", None)
    if isinstance(mapping, dict):
        value = mapping.get(index, mapping.get(str(index), ""))
        return normalize_gender(value, index)
    return normalize_gender("", index)


def tensor_item(value: Any) -> Any:
    if hasattr(value, "item"):
        try:
            return value.item()
        except Exception:
            pass
    return value


def predict_person(model: Any, processor: Any, config: Any, face_crop: Any, body_crop: Any) -> dict[str, Any]:
    import torch

    # MiVOLO v2 的 with_persons_model 需要同时输入人脸与身体；缺任一项都判为未知，
    # 避免把 None 传进模型或产生错误的性别统计。
    if face_crop is None or body_crop is None:
        return {"age": None, "gender": "unknown", "genderConfidence": 0.0}

    inputs: dict[str, Any] = {}
    # 模型 forward 的参数名是 faces_input / body_input（复数），不能写成 face_input。
    face_input = processor(images=[face_crop])["pixel_values"]
    inputs["faces_input"] = face_input.to(device=model.device, dtype=model.dtype)
    body_input = processor(images=[body_crop])["pixel_values"]
    inputs["body_input"] = body_input.to(device=model.device, dtype=model.dtype)
    with torch.inference_mode():
        output = model(**inputs)

    age = float(tensor_item(output.age_output[0]))
    gender_index = int(tensor_item(output.gender_class_idx[0]))
    gender = label_for_gender(config, gender_index)
    gender_confidence = 0.0
    try:
        gender_confidence = float(tensor_item(output.gender_probs[0]))
    except Exception:
        try:
            gender_confidence = float(tensor_item(output.gender_probs[0][gender_index]))
        except Exception:
            pass
    return {
        "age": round(age, 2),
        "gender": gender,
        "genderConfidence": round(gender_confidence, 4),
    }


def patch_torch_load_for_trusted_weights() -> None:
    """Restore pre-2.6 torch.load behavior for locally downloaded model weights.

    PyTorch 2.6 changed the default of ``weights_only`` to True; older
    ultralytics checkpoints contain custom classes and then fail with
    "Weights only load failed". The weights are downloaded by this tool from
    fixed Hugging Face repositories, so loading them with ``weights_only=False``
    is acceptable here.
    """
    import torch

    if getattr(torch.load, "_vam_trusted", False):
        return
    original = torch.load

    def _load(*args: Any, **kwargs: Any):
        kwargs.setdefault("weights_only", False)
        return original(*args, **kwargs)

    _load._vam_trusted = True  # type: ignore[attr-defined]
    torch.load = _load  # type: ignore[assignment]


def detect_images(request: dict[str, Any]) -> dict[str, Any]:
    import cv2
    import numpy as np
    import torch
    from transformers import AutoConfig, AutoImageProcessor, AutoModelForImageClassification
    from ultralytics import YOLO

    patch_torch_load_for_trusted_weights()

    images = request.get("images") or []
    if not images:
        return {"results": [], "errors": [], "device": request.get("device", "auto")}

    # 每处理完一张图就把结果追加到进度文件，Rust 侧实时读取并保存，
    # 这样后台检测能持续更新进度，中断时也不会丢失已完成的结果。
    progress_path = str(request.get("progressPath") or "").strip()
    progress_handle = open(progress_path, "a", encoding="utf-8") if progress_path else None

    def emit_progress(payload: dict[str, Any]) -> None:
        if progress_handle is None:
            return
        progress_handle.write(json.dumps(payload, ensure_ascii=False) + "\n")
        progress_handle.flush()

    requested_device = str(request.get("device") or "auto").strip().lower()
    if requested_device in ("auto", ""):
        device = "cuda:0" if torch.cuda.is_available() else "cpu"
    elif requested_device == "cuda":
        device = "cuda:0" if torch.cuda.is_available() else "cpu"
    else:
        device = "cpu"

    yolo_weights = str(request.get("yoloWeights") or "").strip()
    mivolo_model = str(request.get("mivoloModel") or "").strip()
    if not yolo_weights:
        raise RuntimeError("未配置 YOLO 人体/人脸检测模型路径")
    if not mivolo_model:
        raise RuntimeError("未配置 MiVOLO v2 模型路径")
    if not Path(yolo_weights).is_file():
        raise RuntimeError(f"YOLO 模型文件不存在：{yolo_weights}")
    if not Path(mivolo_model).exists():
        raise RuntimeError(f"MiVOLO v2 模型目录不存在：{mivolo_model}")

    confidence = float(request.get("confidence") or 0.35)
    confidence = min(0.95, max(0.05, confidence))

    detector = YOLO(yolo_weights)
    config = AutoConfig.from_pretrained(mivolo_model, trust_remote_code=True)
    dtype = torch.float16 if device.startswith("cuda") else torch.float32
    model = AutoModelForImageClassification.from_pretrained(
        mivolo_model,
        trust_remote_code=True,
        torch_dtype=dtype,
    ).to(device).eval()
    processor = AutoImageProcessor.from_pretrained(mivolo_model, trust_remote_code=True)

    results: list[dict[str, Any]] = []
    errors: list[dict[str, Any]] = []
    for item in images:
        package_id = int(item["packageId"])
        image_path = str(item.get("path") or "")
        try:
            if not image_path or not Path(image_path).is_file():
                raise RuntimeError("预览图不存在")
            raw = np.fromfile(image_path, dtype=np.uint8)
            image = cv2.imdecode(raw, cv2.IMREAD_COLOR)
            if image is None:
                raise RuntimeError("预览图无法解码")

            prediction = detector.predict(
                source=image,
                conf=confidence,
                verbose=False,
                device=device,
            )[0]
            names = prediction.names or {}
            persons: list[dict[str, Any]] = []
            faces: list[dict[str, Any]] = []
            boxes = getattr(prediction, "boxes", None)
            if boxes is not None:
                for cls_value, conf_value, xyxy in zip(
                    boxes.cls.tolist(), boxes.conf.tolist(), boxes.xyxy.tolist()
                ):
                    class_id = int(cls_value)
                    class_name = str(names.get(class_id, names.get(str(class_id), class_id))).lower()
                    box = [float(value) for value in xyxy]
                    entry = {"box": box, "confidence": float(conf_value), "classId": class_id, "className": class_name}
                    if "person" in class_name or class_name in ("0", "人", "人体"):
                        persons.append(entry)
                    elif "face" in class_name or class_name in ("1", "脸", "人脸"):
                        faces.append(entry)

            persons.sort(key=lambda value: (value["box"][0], value["box"][1]))
            detections: list[dict[str, Any]] = []
            male_count = 0
            female_count = 0
            unknown_count = 0
            for person in persons:
                matched_face = match_face(person["box"], faces)
                face_crop = crop_with_padding(image, matched_face["box"], 0.18) if matched_face else None
                body_crop = crop_with_padding(image, person["box"], 0.05)
                attributes = predict_person(model, processor, config, face_crop, body_crop)
                gender = attributes["gender"]
                if gender == "male":
                    male_count += 1
                elif gender == "female":
                    female_count += 1
                else:
                    unknown_count += 1
                detections.append(
                    {
                        "personBox": [round(value, 1) for value in person["box"]],
                        "personConfidence": round(person["confidence"], 4),
                        "faceBox": [round(value, 1) for value in matched_face["box"]] if matched_face else None,
                        "faceConfidence": round(matched_face["confidence"], 4) if matched_face else None,
                        **attributes,
                    }
                )

            person_count = len(persons)
            results.append(
                {
                    "packageId": package_id,
                    "personCount": person_count,
                    "maleCount": male_count,
                    "femaleCount": female_count,
                    "unknownCount": unknown_count,
                    "faceCount": len(faces),
                    "detections": detections,
                }
            )
            emit_progress(
                {
                    "type": "result",
                    "packageId": package_id,
                    "personCount": person_count,
                    "maleCount": male_count,
                    "femaleCount": female_count,
                    "unknownCount": unknown_count,
                }
            )
        except Exception as error:
            errors.append({"packageId": package_id, "message": str(error)})
            emit_progress(
                {"type": "error", "packageId": package_id, "message": str(error)}
            )

    if progress_handle is not None:
        progress_handle.close()
    return {"results": results, "errors": errors, "device": device}


def _http_get(url: str, timeout: int = 90):
    """Open a URL against an HF-compatible mirror using only the stdlib."""
    import urllib.request

    request = urllib.request.Request(url, headers={"User-Agent": "vam-manager/1.0"})
    return urllib.request.urlopen(request, timeout=timeout)


def _http_download(url: str, target: Path, label: str) -> None:
    """Stream a file to disk, skipping files that are already present."""
    if target.is_file() and target.stat().st_size > 0:
        print(f"{label}: 已存在，跳过", flush=True)
        return
    target.parent.mkdir(parents=True, exist_ok=True)
    part = target.with_name(target.name + ".part")
    with _http_get(url) as response, open(part, "wb") as handle:
        total = int(response.headers.get("Content-Length") or 0)
        written = 0
        next_report = 0
        while True:
            chunk = response.read(1024 * 1024)
            if not chunk:
                break
            handle.write(chunk)
            written += len(chunk)
            if total and written >= next_report:
                print(
                    f"{label}: {written / 1048576:.1f} / {total / 1048576:.1f} MiB",
                    flush=True,
                )
                next_report = written + 50 * 1024 * 1024
    part.replace(target)
    print(f"{label}: 完成（{target.stat().st_size / 1048576:.1f} MiB）", flush=True)


def download_models(request: dict[str, Any]) -> dict[str, Any]:
    """Download official weights through an HF-compatible mirror.

    Deliberately uses only the standard library: downloading models must work
    before the optional torch/transformers environment has been installed.
    """
    import urllib.parse

    yolo_value = str(request.get("yoloWeights") or "").strip()
    mivolo_value = str(request.get("mivoloModel") or "").strip()
    if not yolo_value:
        raise RuntimeError("未配置 YOLO 模型保存路径")
    if not mivolo_value:
        raise RuntimeError("未配置 MiVOLO v2 模型目录")

    endpoint = str(
        request.get("endpoint") or os.environ.get("HF_ENDPOINT") or "https://hf-mirror.com"
    ).strip().rstrip("/")
    if not endpoint.startswith(("http://", "https://")):
        raise RuntimeError(f"模型镜像地址不合法：{endpoint}")

    yolo = Path(yolo_value)
    mivolo = Path(mivolo_value)
    yolo.parent.mkdir(parents=True, exist_ok=True)
    mivolo.mkdir(parents=True, exist_ok=True)

    yolo_repo = "iitolstykh/YOLO-Face-Person-Detector"
    yolo_url = f"{endpoint}/{yolo_repo}/resolve/main/yolov8x_person_face.pt?download=true"
    _http_download(yolo_url, yolo, "YOLO 人体/人脸权重")

    mivolo_repo = "iitolstykh/mivolo_v2"
    with _http_get(f"{endpoint}/api/models/{mivolo_repo}", timeout=60) as response:
        info = json.loads(response.read().decode("utf-8"))
    names = [
        item["rfilename"]
        for item in info.get("siblings", [])
        if isinstance(item, dict) and isinstance(item.get("rfilename"), str)
    ]
    wanted = [
        name
        for name in names
        if Path(name).suffix.lower()
        in (".json", ".py", ".safetensors", ".bin", ".txt", ".md")
    ]
    if not any(name.endswith("model.safetensors") for name in wanted):
        raise RuntimeError(
            "MiVOLO v2 仓库未返回 model.safetensors，镜像可能尚未同步，请稍后重试或更换镜像地址"
        )
    for name in wanted:
        quoted = urllib.parse.quote(name)
        _http_download(
            f"{endpoint}/{mivolo_repo}/resolve/main/{quoted}?download=true",
            mivolo / name,
            f"MiVOLO v2/{name}",
        )
    return {
        "ok": True,
        "yoloWeights": str(yolo),
        "mivoloModel": str(mivolo),
        "files": wanted,
    }


def write_json(path: str, value: Any) -> None:
    target = Path(path)
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(json.dumps(value, ensure_ascii=False, indent=2), encoding="utf-8")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--download-models", action="store_true")
    parser.add_argument("--request")
    parser.add_argument("--response")
    args = parser.parse_args()

    if args.check:
        print(json.dumps(module_status(), ensure_ascii=False))
        return 0

    if not args.request:
        parser.error("--request is required")
    try:
        request = json.loads(Path(args.request).read_text(encoding="utf-8"))
        if args.download_models:
            response = download_models(request)
        else:
            if not args.response:
                parser.error("--response is required for detection")
            response = detect_images(request)
        if args.response:
            write_json(args.response, response)
        else:
            print(json.dumps(response, ensure_ascii=False))
        return 0
    except Exception as error:
        payload = {
            "error": str(error),
            "traceback": traceback.format_exc(limit=8),
            "results": [],
            "errors": [],
        }
        # --response 是可选的；下载等模式未传时不能对 None 调用 Path()，
        # 否则真正的错误会被 TypeError 覆盖掉。
        if args.response:
            write_json(args.response, payload)
        else:
            print(json.dumps(payload, ensure_ascii=False), file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
