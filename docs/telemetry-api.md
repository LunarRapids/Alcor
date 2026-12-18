# Alcor 本地遥测数据接口（Shared Memory API v1）

在 **「设置 → 权限与系统 → 本地遥测数据接口」** 开启后，Alcor 会通过 Windows 本机命名共享内存实时发布只读硬件与帧率读数，供机箱副屏、桌面小组件、OBS 插件或自定义脚本读取。

- **共享内存名称**：`Local\AlcorTelemetryV1`
- **映射大小**：`16,384` 字节（16 KiB）
- **隐私边界**：仅输出聚合硬件与帧率遥测（CPU、内存、GPU、NPU、磁盘、网络、电池、FPS、系统概览），**绝不包含进程列表、命令行、文件路径、网络连接或硬件序列号**。
- **性能开销**：直接复用 Alcor 现有采样结果写入内存，零额外线程、零网络端口、零防火墙弹窗；关闭开关或退出 Alcor 时自动标记离线（`seq = 0`）并释放映射。

---

## 内存布局

共享内存采用 **「256 字节定长 C 结构头 + UTF-8 JSON 区」** 双区设计，由 `seq` 字段提供标准 SeqLock 无锁一致性校验（偶数为完整快照，奇数为写入中，`0` 表示已离线）：

| 偏移（字节） | 长度 | 说明 |
|---|---|---|
| `0..4` | 4 | 魔数 `"ALCR"` |
| `4..8` | 4 | `uint32` 协议版本号（当前为 `1`） |
| `8..12` | 4 | `uint32` `seq`（SeqLock 序号：非零偶数可读，奇数重试，`0` 离线） |
| `12..16` | 4 | `uint32` `flags`（位 0=在线，位 1=插电，位 2=游戏运行，位 3=帧率激活，位 4=RTSS 来源，位 5=有电池，位 6=有 NPU） |
| `16..24` | 8 | `int64` `timestamp_ms`（Unix 毫秒时间戳） |
| `24..32` | 8 | `uint64` `uptime_secs`（系统已运行时长，秒） |
| `32..36` | 4 | `uint32` `sample_interval_ms`（采样间隔，毫秒） |
| `36..40` | 4 | `uint32` `json_offset`（固定为 `256`） |
| `40..44` | 4 | `uint32` `json_len`（UTF-8 JSON 实际字节长度，最大 `16128`） |
| `44..256` | 212 | 核心二进制标量（CPU/内存/主 GPU/NPU/电池/磁盘/网络/FPS，`NaN` 表示该传感器不可用；完整字段定义见 `src-gpui/src/shell/alcor_telemetry.rs`） |
| `256..16384` | ≤ 16128 | 紧凑 UTF-8 JSON（含多 GPU、多磁盘、活动网卡、NPU、电池、FPS/1% Low/0.1% Low/平均帧/帧时间/图形 API 及系统概览） |

---

## 读取示例

### Python（仅使用标准库）

```python
import json, mmap, struct, time

SHM_NAME = "Local\\AlcorTelemetryV1"
SHM_SIZE = 16384

def read_alcor_json():
    with mmap.mmap(-1, SHM_SIZE, tagname=SHM_NAME, access=mmap.ACCESS_READ) as mm:
        for _ in range(5):
            magic, ver, seq1, flags = struct.unpack_from("<4sIII", mm, 0)
            if magic != b"ALCR" or ver != 1 or seq1 == 0 or (seq1 & 1):
                time.sleep(0.002)
                continue
            json_off, json_len = struct.unpack_from("<II", mm, 36)
            raw = mm[json_off : json_off + json_len]
            seq2 = struct.unpack_from("<I", mm, 8)[0]
            if seq1 == seq2:
                return json.loads(raw.decode("utf-8"))
    return None

data = read_alcor_json()
if data:
    print("CPU:", data["cpu"]["utilPercent"], "%  FPS:", data["fps"]["fps"])
```

### C++（微秒级直读二进制头或 JSON）

```cpp
#include <windows.h>
#include <cstdint>
#include <cstring>
#include <iostream>

struct AlcorTelemetryHeaderV1 {
    char     magic[4];
    uint32_t version;
    uint32_t seq;
    uint32_t flags;
    int64_t  timestamp_ms;
    uint64_t uptime_secs;
    uint32_t sample_interval_ms;
    uint32_t json_offset;
    uint32_t json_len;
    uint32_t logical_cores;
    uint32_t process_count;
    uint32_t thread_count;
    uint32_t handle_count;
    int32_t  battery_remaining_mins;
    float    cpu_percent, cpu_temp_c, cpu_clock_mhz, cpu_power_w;
    float    mem_percent, mem_used_mb, mem_total_mb;
    float    gpu_percent, gpu_temp_c, gpu_clock_mhz, gpu_power_w;
    float    gpu_fan_rpm, gpu_vram_used_mb, gpu_vram_total_mb, gpu_vram_percent;
    float    npu_percent, battery_percent, battery_power_w;
    uint64_t disk_read_bps, disk_write_bps, net_rx_bps, net_tx_bps;
    float    fps, fps_1_low, fps_01_low, fps_avg, frametime_ms;
    uint8_t  _reserved[68];
};

int main() {
    HANDLE h = OpenFileMappingW(FILE_MAP_READ, FALSE, L"Local\\AlcorTelemetryV1");
    if (!h) return 1;
    auto* base = static_cast<const uint8_t*>(MapViewOfFile(h, FILE_MAP_READ, 0, 0, 16384));
    if (base) {
        AlcorTelemetryHeaderV1 hdr{};
        for (int tries = 0; tries < 5; ++tries) {
            uint32_t seq1 = *reinterpret_cast<const volatile uint32_t*>(base + 8);
            if (seq1 == 0 || (seq1 & 1)) { Sleep(1); continue; }
            std::memcpy(&hdr, base, sizeof(hdr));
            uint32_t seq2 = *reinterpret_cast<const volatile uint32_t*>(base + 8);
            if (seq1 == seq2 && std::memcmp(hdr.magic, "ALCR", 4) == 0) {
                std::cout << "CPU: " << hdr.cpu_percent << "%  FPS: " << hdr.fps << "\n";
                break;
            }
        }
        UnmapViewOfFile(base);
    }
    CloseHandle(h);
}
```
