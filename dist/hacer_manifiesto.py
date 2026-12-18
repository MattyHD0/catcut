"""Arma ffmpeg.json, el manifiesto que CatCut lee la primera vez que se abre para descargar FFmpeg.

Uso:
    python dist/hacer_manifiesto.py --version 8.1 \
        --base-url https://github.com/USUARIO/catcut/releases/download/ffmpeg \
        windows-x86_64=ffmpeg-windows-x86_64.zip \
        linux-x86_64=ffmpeg-linux-x86_64.tar.xz \
        macos-aarch64=ffmpeg-macos-aarch64.zip

Cada argumento es `plataforma=archivo`. La plataforma es `<sistema>-<arquitectura>` como la ve Rust
(windows, linux, macos / x86_64, aarch64). El archivo tiene que ser .zip o .tar.xz y contener
ffmpeg y ffprobe en cualquier carpeta. Se calcula su tamaño y su huella SHA-256, y la URL final es
`<base-url>/<nombre del archivo>`: súbelos con ese mismo nombre, junto con ffmpeg.json.
"""

import argparse
import hashlib
import json
import os
import sys


def sha256(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        for chunk in iter(lambda: f.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--version", required=True, help="versión de FFmpeg, solo para mostrarla")
    ap.add_argument("--base-url", required=True, help="dirección donde quedan publicados los paquetes")
    ap.add_argument("--license", default="GPL v3", help="licencia de las compilaciones")
    ap.add_argument("--source", default="https://ffmpeg.org/download.html#get-sources",
                    help="enlace al código fuente de FFmpeg (aviso de la GPL)")
    ap.add_argument("--out", default="ffmpeg.json")
    ap.add_argument("paquetes", nargs="+", metavar="plataforma=archivo")
    args = ap.parse_args()

    platforms = {}
    for item in args.paquetes:
        key, sep, path = item.partition("=")
        if not sep or not os.path.isfile(path):
            sys.exit(f"No se entiende o no existe: {item}")
        name = os.path.basename(path)
        if not (name.endswith(".zip") or name.endswith(".tar.xz")):
            sys.exit(f"{name}: el paquete tiene que ser .zip o .tar.xz")
        platforms[key] = {
            "url": args.base_url.rstrip("/") + "/" + name,
            "size": os.path.getsize(path),
            "sha256": sha256(path),
        }
        print(f"{key}: {name} ({platforms[key]['size'] / 1e6:.1f} MB)")

    manifest = {"version": args.version, "license": args.license, "source": args.source, "platforms": platforms}
    with open(args.out, "w", encoding="utf-8", newline="\n") as f:
        json.dump(manifest, f, indent=2, ensure_ascii=False)
        f.write("\n")
    print(f"Escrito {args.out}")


if __name__ == "__main__":
    main()
