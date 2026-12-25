// No arguments: deterministic checks, no D3D device. With arguments: real
// capture device, hidden output, and a QPC-paced synthetic moving source.
// PANEVANTA_TEST_OVERLAY=1..255 selects a non-activating layered output
// at that alpha. PANEVANTA_REQUIRE_ALL_FRAMES=1 requests zero losses.
#define NOMINMAX
#include <windows.h>
#include <d3d11.h>
#include <wrl/client.h>
#include "../FramePacing.h"
#include <filesystem>
#include <fstream>
#include <future>
#include <iomanip>
#include <iostream>
#include <map>
#include <memory>
#include <sstream>
#include <stdexcept>
#include <thread>
#include <vector>

namespace fs = std::filesystem;
using Microsoft::WRL::ComPtr;

static void check(bool ok, const char* message) {
    if (!ok) throw std::runtime_error(message);
}

static void timingTests() {
    constexpr int64_t hz = 10'000'003;
    for (int fps : {24, 30, 60, 120, 180}) for (int factor : {1, 2, 4, 8}) {
        pane::FramePacing clock(hz, fps, factor);
        const int64_t step = hz / (fps * factor);
        const int64_t start = hz * 7200;
        clock.start(start, false);
        for (int n = 0; n < 60 * fps * factor; ++n) {
            const auto deadline = start + n * hz / (fps * factor);
            if (n % factor == 0) clock.start(deadline, false);
            check(clock.deadline() == deadline, "accumulated timer drift");
            check(clock.recover(deadline + step / 8, n % factor, factor) == n % factor, "ordinary frame skipped");
            clock.advance(deadline + step / 8);
        }
        const auto pause = clock.deadline() + hz;
        clock.start(pause, true);
        check(clock.recover(pause + 3 * step, 0, factor) == 0, "delayed original lost");
        clock.advance(pause + 3 * step);
        check(clock.deadline() >= pause + 4 * step, "immediate duplicate deadline");
        if (factor >= 4) {
            const auto late = clock.deadline() + 2 * step;
            check(clock.recover(late, 1, factor) == 3, "overdue interpolation burst");
            clock.advance(late);
            check(clock.deadline() >= late + step, "late group did not recover");
        }
    }
    pane::FramePacing adaptive(96000,60,1,true);
    adaptive.start(10000,false);
    check(adaptive.recover(11800,1,6)==1,"brief delay skipped frame");
    for(int i=0;i<18;++i) {
        const auto t=adaptive.deadline();
        adaptive.advance(t);
        check(adaptive.deadline()-t>=1500,"recovery burst");
    }
    check(adaptive.deadline()==10000+18*1600,"recovery drift");
    check(adaptive.recover(adaptive.deadline()+4800,1,6)==4,"overload recovery");
    pane::FramePacing blockedFlip(96000,60,1,true);
    blockedFlip.start(10000,false);
    blockedFlip.advance(12600);
    for(int i=1;i<26;++i) {
        const auto t=blockedFlip.deadline();
        blockedFlip.advance(t);
        check(blockedFlip.deadline()-t>=1500,"blocked present burst");
    }
    check(blockedFlip.deadline()==10000+26*1600,"blocked present accumulated delay");
    const pane::HeldImage frame{41, 100, 120, 0};
    check(frame.canInterpolate(42, 110) && !frame.canInterpolate(43, 110)
        && !frame.canInterpolate(42, 100) && !pane::HeldImage{}.canInterpolate(1, 110), "source gap");
    std::cout << "CPU pacing and discontinuities OK\n";
}

struct Settings {
    int width, height, fps, factor, quality, sr, hdr, displayHdr, peak;
    float white, scale;
};
using CreateDevice = HRESULT (*)(ID3D11Device**);
using Create = void* (*)(ID3D11Texture2D*, HWND, const Settings*, int, const wchar_t*, const wchar_t*, char*, size_t);
using Submit = int (*)(void*, ID3D11Texture2D*, int64_t, int64_t, char*, size_t);
using Destroy = void (*)(void*);

static int64_t qpc() { LARGE_INTEGER t; QueryPerformanceCounter(&t); return t.QuadPart; }
static int64_t frequency;
static double ms(int64_t ticks) { return 1000. * ticks / frequency; }

static void until(int64_t deadline) {
    static const std::unique_ptr<void, decltype(&CloseHandle)> timer(
        CreateWaitableTimerExW(nullptr, nullptr, 2, TIMER_MODIFY_STATE | SYNCHRONIZE), CloseHandle);
    for (;;) {
        // Device creation may also install a message-only window on this thread.
        // Service it while waiting, as the application does during capture.
        MSG message{};
        while (PeekMessageW(&message, nullptr, 0, 0, PM_REMOVE)) {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        const auto left = deadline - qpc();
        if (left <= 0) return;
        if (timer && left > frequency / 1000) {
            LARGE_INTEGER due{};
            due.QuadPart = -std::max<int64_t>(1, (left - frequency / 5000) * 10'000'000 / frequency);
            const HANDLE handle = timer.get();
            if (SetWaitableTimer(handle, &due, 0, nullptr, nullptr, FALSE)
                && MsgWaitForMultipleObjectsEx(1, &handle, 50, QS_ALLINPUT, MWMO_INPUTAVAILABLE) != WAIT_FAILED) continue;
        }
        if (left > frequency / 50) Sleep(1);
        else SwitchToThread();
    }
}

// DXGI may send synchronous messages while the producer waits on D3D11.
// Keep the window owner available even inside a long submit or teardown.
struct OutputWindow {
    std::promise<HWND> ready;
    std::jthread owner;
    HWND handle;
    OutputWindow(int w, int h) : owner([this, w, h] {
        wchar_t value[8]{};
        const auto length = GetEnvironmentVariableW(L"PANEVANTA_TEST_OVERLAY", value, 8);
        const auto alpha = (length && length < 8) ? std::clamp(_wtoi(value), 0, 255) : 0;
        const auto flags = alpha ? WS_EX_LAYERED | WS_EX_TRANSPARENT : 0;
        RECT area{};
        if (alpha && !SystemParametersInfoW(SPI_GETWORKAREA, 0, &area, 0)) {
            ready.set_value(nullptr);
            return;
        }
        const int width = alpha ? std::min<LONG>(640, area.right - area.left) : w;
        const int height = alpha ? std::min<LONG>(360, area.bottom - area.top) : h;
        HWND hwnd = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | flags, L"STATIC", L"Panevanta pacing test",
            WS_POPUP | WS_DISABLED, area.left, area.top, width, height, nullptr, nullptr, GetModuleHandleW(nullptr), nullptr);
        HWND target = hwnd;
        if (hwnd && alpha) {
            target = SetLayeredWindowAttributes(hwnd, 0, BYTE(alpha), LWA_ALPHA)
                ? CreateWindowExW(WS_EX_TRANSPARENT, L"STATIC", L"", WS_CHILD | WS_VISIBLE | WS_DISABLED,
                    0, 0, width, height, hwnd, nullptr, GetModuleHandleW(nullptr), nullptr) : nullptr;
            if (target) ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        ready.set_value(target);
        if (!target) {
            if (hwnd) DestroyWindow(hwnd);
            return;
        }
        MSG msg{};
        while (GetMessageW(&msg, nullptr, 0, 0) > 0) {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        DestroyWindow(hwnd);
    }), handle(ready.get_future().get()) {
        check(handle != nullptr, "test window");
    }
    ~OutputWindow() { PostThreadMessageW(GetThreadId(owner.native_handle()), WM_QUIT, 0, 0); }
};

struct Input { int64_t captured, sent, done; bool single; };
using Inputs = std::map<int64_t, Input>;
struct MissingTrace {};

static void verify(const fs::path& log, const Inputs& inputs, int64_t begin, int64_t end, int factor, int missed) {
    std::ifstream stream(log);
    std::string line;
    std::map<int64_t, int> originals;
    int64_t lastSequence = 0, first = 0, last = 0;
    int lastPart = -1, shown = 0, generated = 0;
    uint64_t drops = 0;
    bool aggregate = false;
    std::vector<double> latency, intervals, submit;
    while (std::getline(stream, line)) {
        std::istringstream record(line);
        std::string tag;
        record >> tag;
        if (tag == "PANE_RENDER") aggregate = true;
        if (tag == "PANE_DROPS") record >> drops;
        if (tag != "PANE_FRAME") continue;
        int64_t t, sequence, captured;
        int part;
        check(bool(record >> t >> sequence >> part >> captured >> drops), "incomplete frame trace");
        const auto source = inputs.find(sequence);
        check(source != inputs.end() && captured == source->second.captured && t >= source->second.sent,
              "capture timestamp lost");
        check(sequence > lastSequence || (sequence == lastSequence && part > lastPart), "repeated or backwards PTS");
        check(part >= 0 && part < factor, "invalid interpolation index");
        lastSequence = sequence;
        lastPart = part;
        const auto next = std::next(source);
        if (part == 0) {
            ++originals[sequence];
            if (source->second.single && next != inputs.end())
                check(t < next->second.sent, "paused image only rendered after next input");
        } else {
            check(next != inputs.end() && next->first == sequence + 1 && !source->second.single, "interpolated across gap");
            ++generated;
        }
        if (sequence >= begin && sequence < end) {
            if (!first) first = t;
            if (last) intervals.push_back(ms(t - last));
            latency.push_back(ms(t - captured));
            last = t;
            ++shown;
        }
    }
    if (!lastSequence && aggregate) throw MissingTrace{};
    check(lastSequence != 0, "renderer reported no successful presents");
    for (const auto& [sequence, in] : inputs) {
        if (in.single) check(originals[sequence] == 1, "missing single, rare or final paused frame");
        if (sequence >= begin && sequence < end) submit.push_back(ms(in.done - in.sent));
    }
    check(last > first && (factor == 1 || generated > 0), "missing continuous output or interpolation");
    const auto p95 = [](std::vector<double>& values) {
        std::sort(values.begin(), values.end());
        return values[(values.size() * 95 - 1) / 100];
    };
    const double input = double(submit.size()) * frequency / (inputs.at(end).captured - inputs.at(begin).captured);
    std::cout << std::fixed << std::setprecision(2) << "x" << factor << " input=" << input
              << " fps output=" << (shown - 1.) * frequency / (last - first)
              << " fps p95_ms submit=" << p95(submit) << " present_interval=" << p95(intervals)
              << " age=" << p95(latency) << " missed_input=" << missed << " drops=" << drops
              << " shown=" << shown << "/" << (end - begin) * factor << '\n';
    if (GetEnvironmentVariableW(L"PANEVANTA_REQUIRE_ALL_FRAMES", nullptr, 0))
        check(!missed && !drops && shown == (end - begin) * factor, "strict throughput check failed");
}

static void run(HMODULE dll, const fs::path& sdk, const fs::path& log, int fps, int factor, int w, int h) {
    auto deviceFn = reinterpret_cast<CreateDevice>(GetProcAddress(dll, "PaneCreateCaptureDevice"));
    auto create = reinterpret_cast<Create>(GetProcAddress(dll, "PaneCreateCalibrated"));
    auto submit = reinterpret_cast<Submit>(GetProcAddress(dll, "PaneSubmit"));
    auto destroy = reinterpret_cast<Destroy>(GetProcAddress(dll, "PaneDestroy"));
    check(deviceFn && create && submit && destroy, "incomplete DLL interface");
    ComPtr<ID3D11Device> device;
    check(SUCCEEDED(deviceFn(&device)), "NVIDIA D3D11 device unavailable");
    OutputWindow window(w, h);
    D3D11_TEXTURE2D_DESC desc{};
    desc.Width = w; desc.Height = h;
    desc.Format = DXGI_FORMAT_R16G16B16A16_FLOAT;
    desc.ArraySize = desc.MipLevels = desc.SampleDesc.Count = 1;
    desc.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    ComPtr<ID3D11Texture2D> texture[2];
    std::vector<uint16_t> pixels(size_t(w) * h * 4);
    for (int j = 0; j < 2; ++j) {
        for (int i = 0; i < w * h; ++i) {
            const auto offset = size_t(i) * 4;
            pixels[offset] = pixels[offset + 1] = pixels[offset + 2] = ((i % w + 9 * j) / 64) % 2 ? 0x3400 : 0x3c00;
            pixels[offset + 3] = 0x3c00;
        }
        const D3D11_SUBRESOURCE_DATA data{pixels.data(), UINT(w * 8), 0};
        check(SUCCEEDED(device->CreateTexture2D(&desc, &data, &texture[j])), "test texture");
    }
    const Settings settings{w, h, fps, factor, 1, 0, 0, 0, 0, 1.f, 1.f};
    char error[1024]{};
    const auto first = qpc();
    std::unique_ptr<void, Destroy> engine(create(texture[0].Get(), window.handle, &settings, 0, sdk.c_str(), log.c_str(),
                                                  error, sizeof(error)), destroy);
    check(bool(engine), error);
    Inputs inputs;
    const auto send = [&](int64_t seq, int64_t captured, bool single) {
        const auto sent = qpc();
        check(submit(engine.get(), texture[seq % 2].Get(), seq, captured, error, sizeof(error)) != 0, error);
        inputs.emplace(seq, Input{captured, sent, qpc(), single});
    };
    // Deliberately older than the live queue's 200 ms stale threshold. No
    // empty submits during any pause: the last image must drain on its own.
    until(first + frequency / 4);
    send(1, first, true);
    const auto sequenceAt = [&](int64_t t) { return 1 + ((t - first) * fps + frequency / 2) / frequency; };
    for (int delay : {500, 250, 400}) {
        until(qpc() + delay * frequency / 1000);
        const auto now = qpc();
        send(sequenceAt(now), now, true);
    }
    const auto start = qpc() + frequency / 2;
    const auto begin = sequenceAt(start);
    int missed = 0;
    for (int64_t tick = 0; tick <= 3 * fps; ++tick) {
        until(start + tick * frequency / fps);
        const auto now = qpc();
        const auto due = std::min<int64_t>((now - start) * fps / frequency, 3 * fps);
        if (tick && due > tick) {
            missed += int(due - tick);
            tick = due;
        }
        send(begin + tick, now, tick == 3 * fps);
    }
    until(qpc() + frequency / 2);
    const auto resume = qpc();
    send(sequenceAt(resume), resume, true);
    until(qpc() + frequency / 2);
    check(submit(engine.get(), nullptr, 0, 0, error, sizeof(error)) != 0, error);
    engine.reset();
    {
        std::ofstream timing(log, std::ios::app);
        for (const auto& [seq, in] : inputs)
            timing << "PANE_INPUT " << seq << ' ' << in.captured << ' ' << in.sent << ' ' << in.done << '\n';
    }
    verify(log, inputs, begin, begin + 3 * fps, factor, missed);
}

int wmain(int argc, wchar_t** argv) try {
    timingTests();
    if (argc == 1) return 0;
    check(argc == 4 || argc == 5 || argc == 6 || argc == 8,
          "FramePacing.exe DLL SDK LOG_DIRECTORY [fps [factor [width height]]]");
    const int fps = argc > 4 ? std::stoi(argv[4]) : 30;
    const int factor = argc > 5 ? std::stoi(argv[5]) : 0;
    const int width = argc > 6 ? std::stoi(argv[6]) : 960;
    const int height = argc > 7 ? std::stoi(argv[7]) : 540;
    check(fps >= 24 && fps <= 180 && factor >= 0 && factor <= 8 && width > 0 && width <= 8192
          && height > 0 && height <= 8192, "invalid test parameters");
    LARGE_INTEGER hz;
    QueryPerformanceFrequency(&hz);
    frequency = hz.QuadPart;
    SetEnvironmentVariableW(L"PANEVANTA_TRACE_FRAMES", L"1");
    std::unique_ptr<HINSTANCE__, decltype(&FreeLibrary)> dll(LoadLibraryExW(fs::absolute(argv[1]).c_str(), nullptr,
        LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS), FreeLibrary);
    check(bool(dll), "LoadLibraryExW");
    fs::create_directories(argv[3]);
    for (int f : factor ? std::vector<int>{factor} : std::vector<int>{2, 4}) {
        const auto log = fs::path(argv[3]) / ("pacing-" + std::to_string(fps) + "-x" + std::to_string(f) + ".log");
        run(dll.get(), fs::absolute(argv[2]), log, fps, f, width, height);
    }
    return 0;
} catch (const MissingTrace&) {
    std::cerr << "UNSUPPORTED: DLL reports PANE_RENDER only. Rebuild with PANE_FRAME trace support.\n";
    return 3;
} catch (const std::exception& e) {
    std::cerr << "FAIL: " << e.what() << '\n';
    return 1;
}
