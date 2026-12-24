# 局部 OCR 识别实验

Rust 示例只返回文字位置，不会派发输入。依赖 Tesseract 5 动态库和 chi_sim.traineddata。在 Linux 上默认加载 libtesseract.so.5，其他系统需设置 PILOT_TESSERACT_LIB 指向可信动态库的绝对路径。仅在 Linux 上验证过。

每次给标准输入写入固定尺寸的 RGB8 像素，按行连续排列，不带 PNG 头。下例用 Pillow 从 1920×1080 的两张截图中截取相同侧栏。尺寸和坐标需要按实际窗口重新选择。

```sh
cargo build --locked --release --example ocr_watch
python3 - <<'PY' | OMP_THREAD_LIMIT=1 target/release/examples/ocr_watch 145 160 笔记管理
from PIL import Image
import sys
for name in ['home.png', 'home.png', 'manager.png']:
    with Image.open(name) as image:
        sys.stdout.buffer.write(image.convert('RGB').crop((60,253,205,413)).tobytes())
PY
```

每帧输出一行 JSON。hit.center 是相对裁剪区域的像素坐标。识别要求去除空白后整行唯一匹配，每个词置信度至少 80。无匹配、低置信度或重名时 hit 为 null。cached 表示裁剪内容与上次完全相同，包含上次未命中的情况。us 只计像素比较与必要的识别时间，初始化时间单独输出到标准错误。

实际导航应另行核对前台应用、窗口、地址和页面标志。单独识别到“审核中”页签并不能确定某篇笔记的审核状态。不要依据缓存坐标直接提交内容。

多区域模式使用 --regions，每个请求包括宽度、高度、标签 UTF-8 字节数三个大端 u16，随后写标签和 RGB8 裁剪数据。三个数的范围均为 1 到 1024。每次返回一行 JSON，使用方负责按区域缓存。PILOT_OCR_LANG 可设为 eng 或 chi_sim。见 tools/xhs-draft 中的调用示例。
