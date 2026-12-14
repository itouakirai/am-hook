"""用 Emscripten 4.0.23 构建浏览器端空间音频模块。"""
import os
from pathlib import Path
import subprocess

root = Path(__file__).resolve().parents[1]
source = root / 'vendor/apple-spatial'
sources = [source / 'browser.cpp', *sorted((source / 'audio').glob('*/*.cpp'))]
subprocess.run([
    os.environ.get('EMXX', 'em++.bat' if os.name == 'nt' else 'em++'),
    *map(str, sources), '-Iaudio', '-Isrc', '-std=c++20', '-O3', '-msimd128',
    '-fexceptions', '-sDISABLE_EXCEPTION_CATCHING=0', '-sDYNAMIC_EXECUTION=0',
    '-sALLOW_MEMORY_GROWTH=1', '-sSTACK_SIZE=4194304', '-sMODULARIZE=1',
    '-sENVIRONMENT=web,worker', '-sEXPORTED_FUNCTIONS=_malloc,_free',
    '-sEXPORTED_RUNTIME_METHODS=HEAPU8,HEAPF32,UTF8ToString',
    '--embed-file', 'assets@/assets', '-o', str(root / 'web/joc/spatial.mjs'),
], cwd=source, check=True)
