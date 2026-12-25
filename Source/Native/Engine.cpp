#include <windows.h>
#include <d3d11_4.h>
#include <avrt.h>
#include <timeapi.h>
#pragma comment(lib,"winmm.lib")
#pragma comment(lib,"avrt.lib")
struct PlaybackPriority {
    bool timed = timeBeginPeriod(1)==TIMERR_NOERROR;
    DWORD index{};
    HANDLE handle = AvSetMmThreadCharacteristicsW(L"Playback",&index);
    PlaybackPriority(){if(handle) AvSetMmThreadPriority(handle,AVRT_PRIORITY_HIGH);}
    ~PlaybackPriority(){if(handle) AvRevertMmThreadCharacteristics(handle);if(timed)timeEndPeriod(1);}
};
#include <d3dcompiler.h>
#include <dxgi1_6.h>
#include <wrl/client.h>
#include <cuda.h>
#include <cudaD3D11.h>
#include <nvVideoEffects.h>
#include "FramePacing.h"

#include <algorithm>
#include <array>
#include <atomic>
#include <chrono>
#include <condition_variable>
#include <cstdio>
#include <deque>
#include <filesystem>
#include <fstream>
#include <iomanip>
#include <memory>
#include <mutex>
#include <span>
#include <stdexcept>
#include <string>
#include <thread>
#include <utility>
#include <vector>

using Microsoft::WRL::ComPtr;
using namespace std::chrono_literals;
extern "C" NvCVImage* PaneAllocImages(unsigned count);
extern "C" NvCVImage* PaneGetImage(NvCVImage* images, unsigned index);

static void hr(HRESULT result, const char* op) {
    if (FAILED(result)) throw std::runtime_error(std::string(op) + ": HRESULT " + std::to_string(result));
}
static void cv(NvCV_Status result, const char* op) {
    if (result != NVCV_SUCCESS) throw std::runtime_error(std::string(op) + ": NVIDIA VFX " + std::to_string(result));
}
static void cu(CUresult result, const char* op) {
    if (result != CUDA_SUCCESS) throw std::runtime_error(std::string(op) + ": CUDA " + std::to_string(result));
}
template<class T> static T function(HMODULE module, const char* name) {
    auto fn = GetProcAddress(module, name);
    if (!fn) throw std::runtime_error(std::string("Missing function: ") + name);
    return reinterpret_cast<T>(fn);
}
static int64_t qpc() { LARGE_INTEGER t; QueryPerformanceCounter(&t); return t.QuadPart; }

constexpr int maxFrames = 8;

struct Settings {
    int width, height, fps, factor, quality, sr, hdr, displayHdr, peak;
    float white, scale;
};

#define STR0(value) #value
#define STR(value) STR0(value)
#define CUDA_FUNCTIONS(F) F(cuInit); F(cuD3D11GetDevice); F(cuDevicePrimaryCtxRetain); F(cuDevicePrimaryCtxRelease); \
    F(cuCtxSetCurrent); F(cuStreamCreate); F(cuStreamDestroy); F(cuStreamSynchronize); \
    F(cuGraphicsD3D11RegisterResource); F(cuGraphicsUnregisterResource); F(cuGraphicsMapResources); \
    F(cuGraphicsUnmapResources); F(cuGraphicsResourceGetMappedPointer)
#define VFX_FUNCTIONS(F) F(NvVFX_CreateEffect); F(NvVFX_DestroyEffect); F(NvVFX_SetU32); F(NvVFX_SetF32); F(NvVFX_SetImage); \
    F(NvVFX_SetCudaStream); F(NvVFX_Load); F(NvVFX_Run)
#define FIELD(fn) decltype(&fn) fn##P{}
#define CALL_CU(fn, ...) cu(fn##P(__VA_ARGS__), #fn)
#define CALL_VFX(fn, ...) cv(fn##P(__VA_ARGS__), #fn)

struct Compute {
    unsigned activeMultiplier = 0;
    CUDA_FUNCTIONS(FIELD);
    VFX_FUNCTIONS(FIELD);
    FIELD(NvCVImage_Init);
    HMODULE driver{}, vfx{}, image{};
    DLL_DIRECTORY_COOKIE coreDir{}, featureDir{};
    CUdevice gpu{};
    CUcontext context{};
    CUstream stream{};
    NvVFX_Handle effect{};
    NvCVImage* images{};
    std::vector<CUgraphicsResource> registrations;

    void Setup(IDXGIAdapter* adapter, const Settings& s, int width, int height, const wchar_t* sdkName, bool automaticShots) {
        const std::filesystem::path sdk(sdkName);
        auto bin = sdk / L"bin";
        auto feature = sdk / L"features/nvvfxvideoframegeneration/bin";
        if (!std::filesystem::is_regular_file(bin / L"NVVideoEffects.dll"))
            throw std::runtime_error("Missing NVIDIA-VideoFX/bin/NVVideoEffects.dll");
        SetEnvironmentVariableW(L"NV_VIDEO_EFFECTS_PATH", sdk.c_str());
        coreDir = AddDllDirectory(bin.c_str());
        featureDir = AddDllDirectory(feature.c_str());
        const auto loadFlags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_DEFAULT_DIRS;
        driver = LoadLibraryExW(L"nvcuda.dll", nullptr, LOAD_LIBRARY_SEARCH_SYSTEM32);
        image = LoadLibraryExW((bin / L"NVCVImage.dll").c_str(), nullptr, loadFlags);
        vfx = LoadLibraryExW((bin / L"NVVideoEffects.dll").c_str(), nullptr, loadFlags);
        if (!driver || !image || !vfx)
            throw std::runtime_error("Could not load NVIDIA CUDA / Video Effects SDK");
#define GET_CU(fn) fn##P = function<decltype(fn##P)>(driver, STR(fn))
#define GET_VFX(fn) fn##P = function<decltype(fn##P)>(vfx, #fn)
        CUDA_FUNCTIONS(GET_CU);
        VFX_FUNCTIONS(GET_VFX);
#undef GET_CU
#undef GET_VFX
        NvCVImage_InitP = function<decltype(NvCVImage_InitP)>(image, "NvCVImage_Init");
        CALL_CU(cuInit, 0);
        CALL_CU(cuD3D11GetDevice, &gpu, adapter);
        CALL_CU(cuDevicePrimaryCtxRetain, &context, gpu);
        CALL_CU(cuCtxSetCurrent, context);
        CALL_CU(cuStreamCreate, &stream, CU_STREAM_NON_BLOCKING);
        CALL_VFX(NvVFX_CreateEffect, "VideoFrameGeneration", &effect);
        CALL_VFX(NvVFX_SetCudaStream, effect, NVVFX_CUDA_STREAM, stream);
        CALL_VFX(NvVFX_SetU32, effect, "InputWidth", width);
        CALL_VFX(NvVFX_SetU32, effect, "InputHeight", height);
        CALL_VFX(NvVFX_SetU32, effect, "Mode", s.quality);
        CALL_VFX(NvVFX_SetU32, effect, "AutomaticShotChangeDetectionEnabled", automaticShots ? 1u : 0u);
        CALL_VFX(NvVFX_Load, effect);
        CALL_VFX(NvVFX_SetU32, effect, "FrameMultiplier", s.factor);
        activeMultiplier = s.factor;
        CALL_VFX(NvVFX_SetU32, effect, "ShotChange", 0);
        images = PaneAllocImages(maxFrames + 1);
        if (!images) throw std::bad_alloc();
    }
    CUgraphicsResource Register(ID3D11Buffer* buffer) {
        CUgraphicsResource registration{};
        CALL_CU(cuGraphicsD3D11RegisterResource, &registration, buffer, CU_GRAPHICS_REGISTER_FLAGS_NONE);
        registrations.push_back(registration);
        return registration;
    }
    void Generate(CUgraphicsResource previous, CUgraphicsResource current,
                  std::span<const CUgraphicsResource> outputs, int width, int height, bool pq, bool adaptive = false, float timestep = 0.f) {
        const unsigned multiplier = timestep > 0 ? 0 : unsigned(outputs.size()+1);
        if (adaptive && activeMultiplier != multiplier) {
            CALL_VFX(NvVFX_SetU32, effect, "FrameMultiplier", multiplier);
            activeMultiplier = multiplier;
        }
        std::array<CUgraphicsResource, maxFrames + 1> entries;
        std::copy(outputs.begin(), outputs.end(), entries.begin());
        entries[outputs.size()] = previous;
        entries[outputs.size() + 1] = current;
        const auto entryCount = static_cast<unsigned>(outputs.size() + 2);
        CALL_CU(cuGraphicsMapResources, entryCount, entries.data(), stream);
        try {
            const auto pixel = pq ? NVCV_RGB10A2 : NVCV_BGRA;
            const auto type = pq ? NVCV_P32 : NVCV_U8;
            // Use the C image view ABI to keep allocation and lifetime with CUDA / D3D11.
            auto pointer = [&](CUgraphicsResource entry) {
                CUdeviceptr address;
                size_t size;
                CALL_CU(cuGraphicsResourceGetMappedPointer, &address, &size, entry);
                if (size < size_t(width) * height * 4) throw std::runtime_error("CUDA buffer too small");
                return address;
            };
            // The mapped addresses can change at every map. Keep one view
            // per destination so asynchronous runs never share a descriptor.
            auto bind = [&](unsigned i, CUgraphicsResource resource, const char* name) {
                auto* view = PaneGetImage(images, i);
                cv(NvCVImage_InitP(view, width, height, width * 4, reinterpret_cast<void*>(pointer(resource)),
                                   pixel, type, NVCV_CHUNKY, NVCV_CUDA), "NvCVImage_Init");
                CALL_VFX(NvVFX_SetImage, effect, name, view);
            };
            bind(0, previous, NVVFX_INPUT_IMAGE_0);
            bind(1, current, NVVFX_INPUT_IMAGE_1);
            for (unsigned i = 0; i < outputs.size(); ++i) {
                bind(i + 2, outputs[i], NVVFX_OUTPUT_IMAGE);
                if (timestep > 0) { CALL_VFX(NvVFX_SetF32, effect, "Timestep", timestep); }
                else { CALL_VFX(NvVFX_SetU32, effect, "FrameIndex", i + 1); }
                CALL_VFX(NvVFX_Run, effect, 0);
            }
        } catch (...) {
            cuGraphicsUnmapResourcesP(entryCount, entries.data(), stream);
            throw;
        }
        CALL_CU(cuGraphicsUnmapResources, entryCount, entries.data(), stream);
    }
    ~Compute() {
        if (stream) cuStreamSynchronizeP(stream);
        if (effect) NvVFX_DestroyEffectP(effect);
        std::free(images);
        for (auto r : registrations) cuGraphicsUnregisterResourceP(r);
        if (stream) cuStreamDestroyP(stream);
        if (context) { cuCtxSetCurrentP(nullptr); cuDevicePrimaryCtxReleaseP(gpu); }
        if (vfx) FreeLibrary(vfx);
        if (image) FreeLibrary(image);
        if (driver) FreeLibrary(driver);
        if (coreDir) RemoveDllDirectory(coreDir);
        if (featureDir) RemoveDllDirectory(featureDir);
    }
};

// NVIDIA D3D11 video processor extensions. These are also used by the legacy Panevanta engine.
constexpr GUID srExtension{0xd43ce1b3, 0x1f4b, 0x48ac, {0xba,0xee,0xc3,0xc2,0x53,0x75,0xe6,0xf7}};
constexpr GUID hdrExtension{0xfdd62bb4, 0x620b, 0x4fd7, {0x9a,0xb3,0x1e,0x59,0xd0,0xd5,0x44,0xb3}};
constexpr auto sdrSpace = DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709;
constexpr auto hdrSpace = DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;

struct Vpp {
    ComPtr<ID3D11VideoContext1> context;
    ComPtr<ID3D11VideoProcessor> processor;
    ComPtr<ID3D11VideoProcessorInputView> input;
    ComPtr<ID3D11VideoProcessorOutputView> output;
    unsigned frame{};
    void Setup(ID3D11Device* device, ID3D11DeviceContext* gfx, ID3D11Texture2D* in, ID3D11Texture2D* out, const Settings& s) {
        ComPtr<ID3D11VideoDevice> video;
        hr(device->QueryInterface(IID_PPV_ARGS(&video)), "D3D11 Video Device");
        hr(gfx->QueryInterface(IID_PPV_ARGS(&context)), "D3D11 Video Context");
        D3D11_TEXTURE2D_DESC a{}, b{};
        in->GetDesc(&a);
        out->GetDesc(&b);
        D3D11_VIDEO_PROCESSOR_CONTENT_DESC desc{};
        desc.InputFrameFormat = D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE;
        desc.InputFrameRate = desc.OutputFrameRate = {static_cast<unsigned>(s.fps), 1};
        desc.InputWidth = a.Width; desc.InputHeight = a.Height;
        desc.OutputWidth = b.Width; desc.OutputHeight = b.Height;
        desc.Usage = D3D11_VIDEO_USAGE_PLAYBACK_NORMAL;
        ComPtr<ID3D11VideoProcessorEnumerator> types;
        hr(video->CreateVideoProcessorEnumerator(&desc, &types), "Create NVIDIA video processor enumerator");
        hr(video->CreateVideoProcessor(types.Get(), 0, &processor), "Create NVIDIA video processor");
        D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC id{};
        id.ViewDimension = D3D11_VPIV_DIMENSION_TEXTURE2D;
        D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC od{};
        od.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D;
        hr(video->CreateVideoProcessorInputView(in, types.Get(), &id, &input), "Create video processor input view");
        hr(video->CreateVideoProcessorOutputView(out, types.Get(), &od, &output), "Create video processor output view");
        const RECT inputBox{0, 0, LONG(a.Width), LONG(a.Height)};
        const RECT outputBox{0, 0, LONG(b.Width), LONG(b.Height)};
        context->VideoProcessorSetStreamSourceRect(processor.Get(), 0, TRUE, &inputBox);
        context->VideoProcessorSetStreamDestRect(processor.Get(), 0, TRUE, &outputBox);
        context->VideoProcessorSetOutputTargetRect(processor.Get(), TRUE, &outputBox);
        context->VideoProcessorSetStreamAutoProcessingMode(processor.Get(), 0, FALSE);
        context->VideoProcessorSetStreamFrameFormat(processor.Get(), 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
        context->VideoProcessorSetStreamOutputRate(processor.Get(), 0, D3D11_VIDEO_PROCESSOR_OUTPUT_RATE_NORMAL, FALSE, nullptr);
        if (s.hdr) {
            unsigned supported = 0;
            hr(context->VideoProcessorGetStreamExtension(processor.Get(), 0, &hdrExtension, sizeof(supported), &supported),
               "Query NVIDIA RTX Video HDR");
            if (!supported) throw std::runtime_error("NVIDIA RTX Video HDR is unavailable");
            unsigned settings[]{4, 3, 1};
            hr(context->VideoProcessorSetStreamExtension(processor.Get(), 0, &hdrExtension, sizeof(settings), settings),
               "Enable NVIDIA RTX Video HDR");
        }
        context->VideoProcessorSetStreamColorSpace1(processor.Get(), 0, sdrSpace);
        context->VideoProcessorSetOutputColorSpace1(processor.Get(), s.hdr ? hdrSpace : sdrSpace);
        if (s.sr) {
            unsigned settings[]{1, 2, 1};
            hr(context->VideoProcessorSetStreamExtension(processor.Get(), 0, &srExtension, sizeof(settings), settings),
               "Enable NVIDIA RTX Super Resolution");
        }
    }
    void Run() {
        D3D11_VIDEO_PROCESSOR_STREAM stream{};
        stream.Enable = TRUE;
        stream.InputFrameOrField = frame;
        stream.pInputSurface = input.Get();
        hr(context->VideoProcessorBlt(processor.Get(), output.Get(), frame, 1, &stream), "NVIDIA video processing");
        ++frame;
    }
};

static const char* shaders = R"(
Texture2D<float4> image : register(t0);
Buffer<uint> pixels : register(t1);
RWBuffer<uint> packed : register(u0);
Texture2D<float4> referenceRGB : register(t1);
groupshared uint different;
groupshared uint softTiles;
groupshared uint mass;
groupshared uint energy;
groupshared int tile[16];
[numthreads(16,16,1)]
void MotionRGB(uint3 pos:SV_DispatchThreadID,uint lane:SV_GroupIndex){
 if(lane<16)tile[lane]=0;
 if(!lane){different=0;softTiles=0;mass=0;energy=0;}
 GroupMemoryBarrierWithGroupSync();
 float3 delta=(image.Load(int3(pos.xy,0)).rgb-referenceRGB.Load(int3(pos.xy,0)).rgb)*255;
 float d=dot(abs(delta),float3(.28,.52,.20));
 InterlockedAdd(tile[(lane/64)*4+(lane%16)/4],(int)round(dot(delta,float3(.25,.60,.15))));
 InterlockedAdd(energy,(uint)ceil(d));
 if(d>12)InterlockedAdd(mass,(uint)min(80.,d-12));
 GroupMemoryBarrierWithGroupSync();
 if(lane<16){
    int magnitude=abs(tile[lane]);
    if(magnitude>48)InterlockedAdd(different,1);
    if(magnitude>22)InterlockedAdd(softTiles,1);
 }
 GroupMemoryBarrierWithGroupSync();
 if(!lane){
 InterlockedAdd(packed[1],energy/256);
 if(energy)InterlockedOr(packed[3],1);
 // Keep local line animation and coherent low-contrast pans. A lone
 // compression block with a small shift is insufficient evidence.
 if(mass>=1500 || (mass>=650 && different>=6))InterlockedOr(packed[0],0x80000000);
 if(different>=4)InterlockedAdd(packed[0],1);
 if(softTiles>=5)InterlockedAdd(packed[2],1);
 }
}
[numthreads(16,16,1)]
void CompareRGB(uint3 pos:SV_DispatchThreadID, uint lane:SV_GroupIndex) {
    if (!lane) different=0;
    GroupMemoryBarrierWithGroupSync();
    if(any(image.Load(int3(pos.xy,0)).rgb != referenceRGB.Load(int3(pos.xy,0)).rgb))
        InterlockedOr(different,1);
    GroupMemoryBarrierWithGroupSync();
    if (!lane && different) InterlockedOr(packed[0],1);
}
cbuffer Config : register(b0) { uint width; uint height; uint inputPQ; uint outputPQ; float white; float peak; float2 pad; };
RWTexture2D<uint> plane : register(u1);
[numthreads(16,16,1)]
void Encode420(uint3 id : SV_DispatchThreadID) {
    uint w,h; image.GetDimensions(w,h);
    uint2 p=id.xy*2;
    if(p.x>=w || p.y>=h) return;
    bool hdr=outputPQ!=0;
    float3 k=hdr?float3(.2627,.6780,.0593):float3(.2126,.7152,.0722);
    float scale=hdr?4:1;
    uint shift=hdr?6:0;
    float3 avg=0;
    [unroll] for(uint y=0;y<2;y++) {
        [unroll] for(uint x=0;x<2;x++) {
            uint2 q=p+uint2(x,y);
            float3 rgb=image[q].rgb;
            avg+=rgb*.25;
            plane[q]=uint(round(scale*(16+219*dot(rgb,k))))<<shift;
        }
    }
    float luma=dot(avg,k);
    float2 uv=128+112*(avg.br-luma)/(1-k.br);
    plane[p+uint2(0,h-id.y)]=uint(round(scale*uv.x))<<shift;
    plane[p+uint2(1,h-id.y)]=uint(round(scale*uv.y))<<shift;
}
SamplerState linearClamp : register(s0);

struct Vertex { float4 position : SV_Position; float2 uv : TEXCOORD0; };
Vertex VS(uint id : SV_VertexID) {
    Vertex result;
    result.uv = float2((id << 1) & 2, id & 2);
    result.position = float4(result.uv * float2(2,-2) + float2(-1,1),0,1);
    return result;
}
float3 srgb(float3 light) {
    return lerp(light * 12.92, 1.055 * pow(light, 1.0/2.4) - 0.055, step(0.0031308, light));
}
float3 pq(float3 value) {
    float3 y = pow(saturate(value), 2610.0/16384.0);
    return pow((3424.0/4096.0 + (2413.0/128.0)*y) / (1 + (2392.0/128.0)*y), 2523.0/32.0);
}
float3 fromPQ(float3 code) {
    float3 v = pow(saturate(code), 32.0/2523.0);
    return pow(max(v - 3424.0/4096.0, 0) / max((2413.0/128.0) - (2392.0/128.0)*v, 1e-6), 16384.0/2610.0);
}
float3 compressHighlights(float3 light, float knee, float limit) {
    float value = max(light.r, max(light.g, light.b));
    float over = max(value - knee, 0);
    float headroom = limit - knee;
    float mapped = min(value, knee) + (headroom * over) / (headroom + over);
    return light * (value > 0 ? mapped / value : 1);
}
float4 Normalize(Vertex i) : SV_Target {
    float3 sc = image.SampleLevel(linearClamp, i.uv, 0).rgb;
    if (inputPQ != 0) {
        float3 bt2020 = mul(float3x3(.627404,.329283,.043313,.069097,.919540,.011362,.016391,.088013,.895595), sc);
        return float4(pq(bt2020 * .008),1);
    }
    return float4(srgb(saturate(sc / white)),1);
}
[numthreads(16,16,1)]
void Pack(uint3 id : SV_DispatchThreadID) {
    if (id.x >= width || id.y >= height) return;
    float3 value = saturate(image[id.xy].rgb);
    uint3 c = (uint3)round(value * (inputPQ != 0 ? 1023 : 255));
    packed[id.x + width * id.y] = inputPQ != 0 ? (c.r | (c.g << 10) | (c.b << 20) | 0xc0000000)
                                               : (c.b | (c.g << 8) | (c.r << 16) | 0xff000000);
}
float3 unpack(uint2 xy) {
    uint p = pixels[xy.x + xy.y * width];
    return inputPQ != 0 ? float3(p & 1023, (p>>10)&1023, (p>>20)&1023)/1023.0
                       : float3((p>>16)&255, (p>>8)&255, p&255)/255.0;
}
float4 Present(Vertex i) : SV_Target {
    float2 coord = clamp(i.uv * float2(width,height) - .5, 0, float2(width-1,height-1));
    uint2 lo = (uint2)coord, hi = min(lo+1, uint2(width-1,height-1));
    float2 f = frac(coord);
    float3 c = lerp(lerp(unpack(lo),unpack(uint2(hi.x,lo.y)),f.x),lerp(unpack(uint2(lo.x,hi.y)),unpack(hi),f.x),f.y);
    if (inputPQ != 0 && outputPQ == 0) {
        float3 nits = fromPQ(c) * 10000;
        float3 rgb = mul(float3x3(1.66049,-.58764,-.07285,-.12455,1.13290,-.00835,-.01815,-.10058,1.11873),nits);
        c = srgb(saturate(compressHighlights(rgb / white, 70, 100) / 100));
    } else if (inputPQ != 0 && outputPQ != 0 && peak > 0) {
        float knee = min(80 * white, peak * .55);
        if (max(c.r, max(c.g, c.b)) > pq(knee / 10000).r) {
            // Scale RGB together in linear light to retain highlight detail and hue.
            c = pq(compressHighlights(fromPQ(c) * 10000, knee, peak) / 10000);
        }
    }
    return float4(c,1);
}
)";

struct Frame {
    ComPtr<ID3D11Buffer> data;
    ComPtr<ID3D11ShaderResourceView> view;
    ComPtr<ID3D11UnorderedAccessView> write;
    CUgraphicsResource cuda{};
};
#ifdef PANEVANTA_PROFILE
struct SubmitTimes { int64_t source, enter, locked, prepared, generated; };
#endif
struct Group {
    std::array<Frame, maxFrames> frames;
    int64_t sequence{};
    int64_t captured{};
    int count{};
    bool repeatFirst{};
    bool still{};
#ifdef PANEVANTA_PROFILE
    SubmitTimes times{};
#endif
};
struct Config { unsigned width, height, inputPQ, outputPQ; float white, peak, pad[2]; };

class Engine {
    Settings s;
    bool target60 = false;
    int64_t animationOrigin = 0;
    HWND hwnd;
    int width, height;
    bool hdrInput, hdrFrames, hdrOutput;
    std::atomic_int hdrPeak;
    ComPtr<ID3D11Device> dev;
    ComPtr<ID3D11DeviceContext> ctx;
    ComPtr<ID3D11Multithread> multi;
    struct ContextGuard {
        ID3D11Multithread* multi;
        explicit ContextGuard(ID3D11Multithread* protection) : multi(protection) { multi->Enter(); }
        ~ContextGuard() { multi->Leave(); }
    };
    ComPtr<ID3D11Texture2D> normalized, processed, captureCopy;
    ComPtr<ID3D11RenderTargetView> inputRT, backRT;
    ComPtr<ID3D11ShaderResourceView> normalizedView, processedView, captureView;
    struct InputBinding {
        ComPtr<ID3D11Texture2D> texture;
        ComPtr<ID3D11ShaderResourceView> view;
    };
    std::array<InputBinding, 3> inputBindings;
    size_t nextInputBinding{};
    ComPtr<ID3D11VertexShader> vs;
    ComPtr<ID3D11PixelShader> normalize, present;
    ComPtr<ID3D11ComputeShader> pack;
    ComPtr<ID3D11SamplerState> sampler;
    ComPtr<ID3D11Buffer> normalizeConstants, packConstants, presentConstants;
    Config lastPresentConstants{};
    ComPtr<IDXGISwapChain3> swap;
    UINT swapFlags = 0;

    UINT displayWidth{}, displayHeight{};
    Vpp vpp;
    std::array<Frame, 2> pair;
    // One group can render while the producer replaces the single pending group.
    std::array<Group, 10> groups;
    std::unique_ptr<Compute> compute;
    int slot{};
    pane::HeldImage resumeImage{};
    pane::HeldImage held; // queueMutex also protects transfer of a quiet source to the renderer
#ifdef PANEVANTA_PROFILE
    SubmitTimes heldTimes{};
#endif
    int64_t frequency{};
    std::ofstream log;
    std::mutex gpuMutex, queueMutex;
    std::condition_variable signal;
    std::deque<int> available{0, 1}, pending;
    std::thread output;
    const std::unique_ptr<void, decltype(&CloseHandle)> stopEvent{
        CreateEventW(nullptr, TRUE, FALSE, nullptr), CloseHandle};
    const std::unique_ptr<void, decltype(&CloseHandle)> renderFinished{
        CreateEventW(nullptr, TRUE, FALSE, nullptr), CloseHandle};
    std::atomic_bool stopping{false}, failed{false};
    std::atomic<uint64_t> drops{0};
    std::string renderError;

    static ComPtr<ID3DBlob> Compile(const char* entry, const char* profile) {
        ComPtr<ID3DBlob> blob, error;
        const auto result = D3DCompile(shaders, std::strlen(shaders), nullptr, nullptr, nullptr,
                                       entry, profile, D3DCOMPILE_OPTIMIZATION_LEVEL3, 0, &blob, &error);
        if (FAILED(result) && error) throw std::runtime_error(static_cast<const char*>(error->GetBufferPointer()));
        hr(result, entry);
        return blob;
    }
    void MakeTexture(UINT w, UINT h, DXGI_FORMAT fmt, UINT bind, ID3D11Texture2D** out) {
        D3D11_TEXTURE2D_DESC d{};
        d.Width = w; d.Height = h; d.MipLevels = d.ArraySize = d.SampleDesc.Count = 1;
        d.Format = fmt; d.BindFlags = bind;
        hr(dev->CreateTexture2D(&d, nullptr, out), "Create video texture");
    }
    void MakeFrame(Frame& frame, bool writable, bool cuda) {
        D3D11_BUFFER_DESC d{};
        d.ByteWidth = width * height * 4;
        d.BindFlags = D3D11_BIND_SHADER_RESOURCE | (writable ? D3D11_BIND_UNORDERED_ACCESS : 0);
        hr(dev->CreateBuffer(&d, nullptr, &frame.data), "Create packed video buffer");
        D3D11_SHADER_RESOURCE_VIEW_DESC srv{};
        srv.Format = DXGI_FORMAT_R32_UINT;
        srv.ViewDimension = D3D11_SRV_DIMENSION_BUFFER;
        srv.Buffer.NumElements = width * height;
        hr(dev->CreateShaderResourceView(frame.data.Get(), &srv, &frame.view), "Create packed shader view");
        if (writable) {
            D3D11_UNORDERED_ACCESS_VIEW_DESC uav{};
            uav.Format = DXGI_FORMAT_R32_UINT;
            uav.ViewDimension = D3D11_UAV_DIMENSION_BUFFER;
            uav.Buffer.NumElements = width * height;
            hr(dev->CreateUnorderedAccessView(frame.data.Get(), &uav, &frame.write), "Create packed UAV");
        }
        if (cuda) frame.cuda = compute->Register(frame.data.Get());
    }
    Config Values(bool pq, bool outputPQ) const {
        const float peak = outputPQ ? float(hdrPeak.load(std::memory_order_relaxed)) : 0.f;
        return {UINT(width), UINT(height), pq ? 1u : 0u, outputPQ ? 1u : 0u, s.white, peak, {}};
    }
    void Draw(ID3D11RenderTargetView* rt, ID3D11PixelShader* ps, UINT w, UINT h,
              ID3D11ShaderResourceView* texture, ID3D11ShaderResourceView* buffer, ID3D11Buffer* cb) {
        ID3D11ShaderResourceView* inputs[]{texture, buffer};
        ID3D11ShaderResourceView* empty[2]{};
        ID3D11SamplerState* clamp = sampler.Get();
        D3D11_VIEWPORT viewport{0, 0, float(w), float(h), 0, 1};
        ctx->OMSetRenderTargets(1, &rt, nullptr);
        ctx->RSSetViewports(1, &viewport);
        ctx->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        ctx->VSSetShader(vs.Get(), nullptr, 0);
        ctx->PSSetShader(ps, nullptr, 0);
        ctx->PSSetShaderResources(0, 2, inputs);
        ctx->PSSetSamplers(0, 1, &clamp);
        ctx->PSSetConstantBuffers(0, 1, &cb);
        ctx->Draw(3, 0);
        ctx->OMSetRenderTargets(0, nullptr, nullptr);
        ctx->PSSetShaderResources(0, 2, empty);
    }
    void Prepare(ID3D11Texture2D* texture, Frame& dst) {
        auto binding = std::find_if(inputBindings.begin(), inputBindings.end(),
            [texture](const InputBinding& entry) { return entry.texture.Get() == texture; });
        if (binding == inputBindings.end()) {
            binding = inputBindings.begin() + nextInputBinding;
            nextInputBinding = (nextInputBinding + 1) % inputBindings.size();
            D3D11_TEXTURE2D_DESC source{};
            texture->GetDesc(&source);
            binding->view.Reset();
            if (source.BindFlags & D3D11_BIND_SHADER_RESOURCE) {
                hr(dev->CreateShaderResourceView(texture, nullptr, &binding->view), "Capture shader view");
            } else if (!captureCopy) {
                MakeTexture(source.Width, source.Height, source.Format, D3D11_BIND_SHADER_RESOURCE, &captureCopy);
                hr(dev->CreateShaderResourceView(captureCopy.Get(), nullptr, &captureView), "Create capture view");
            }
            binding->texture = texture;
        }
        auto* sourceView = binding->view.Get();
        if (!sourceView) {
            ctx->CopyResource(captureCopy.Get(), texture);
            sourceView = captureView.Get();
        }
        Draw(inputRT.Get(), normalize.Get(), s.width, s.height, sourceView, nullptr, normalizeConstants.Get());
        if (processed) vpp.Run();
        auto* source = processed ? processedView.Get() : normalizedView.Get();
        ID3D11UnorderedAccessView* write = dst.write.Get();
        ID3D11Buffer* cb = packConstants.Get();
        ctx->CSSetShader(pack.Get(), nullptr, 0);
        ctx->CSSetShaderResources(0, 1, &source);
        ctx->CSSetUnorderedAccessViews(0, 1, &write, nullptr);
        ctx->CSSetConstantBuffers(0, 1, &cb);
        ctx->Dispatch((width + 15) / 16, (height + 15) / 16, 1);
        source = nullptr;
        write = nullptr;
        ctx->CSSetShaderResources(0, 1, &source);
        ctx->CSSetUnorderedAccessViews(0, 1, &write, nullptr);
    }
    int NextGroup(int lastImage, bool& repaint) {
        std::unique_lock lock(queueMutex);
        while (!stopping) {
            if (!pending.empty()) {
                const int index = pending.front();
                pending.pop_front();
                return index;
            }
            if (!held.due) {
                // Only the final tone curve changed. Reclaim the last original
                // under the queue lock, never a resource being written by CUDA.
                // This also works on a paused WGC source with no new frames.
                if (lastImage >= 0 && s.hdr && hdrOutput
                        && int(lastPresentConstants.peak) != hdrPeak.load(std::memory_order_relaxed)) {
                    const auto image = std::find(available.begin(), available.end(), lastImage);
                    if (image != available.end()) {
                        available.erase(image);
                        groups[lastImage].still = true;
                        repaint = true;
                        return lastImage;
                    }
                }
                signal.wait(lock);
                continue;
            }
            const auto left = held.due - qpc();
            if (left > 0) {
                signal.wait_for(lock, std::chrono::microseconds((left * 1'000'000 + frequency - 1) / frequency));
                continue;
            }
            // Only this consumer holds active groups. No pending group and a
            // held input mean the producer is idle. Claim and copy under the
            // queue lock before it may reuse or map the pair for CUDA.
            if (available.empty()) {
                signal.wait_for(lock, std::chrono::milliseconds(1));
                continue;
            }
            const int index = available.front();
            available.pop_front();
            auto& g = groups[index];
            g.sequence = held.sequence;
            g.captured = held.captured;
            g.count = 1;
            g.still = true;
#ifdef PANEVANTA_PROFILE
            g.times = heldTimes;
#endif
            ContextGuard context(multi.Get());
            ctx->CopyResource(g.frames[0].data.Get(), pair[held.slot].data.Get());
            if(target60) resumeImage=held;
            held = {};
            return index;
        }
        return -1;
    }

    void RenderLoop() noexcept {
        try {
            SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
#ifdef PANE_DIAGNOSTIC
        ComPtr<ID3D11Texture2D> probe, staging[6];
        ComPtr<ID3D11RenderTargetView> probeRT;
        unsigned tick=0;
        std::ofstream dump;
        if(GetEnvironmentVariableW(L"PANE_PROBE",nullptr,0)){
            dump.open("probe.bin",std::ios::binary|std::ios::trunc);
            MakeTexture(160,90,DXGI_FORMAT_R8G8B8A8_UNORM,D3D11_BIND_RENDER_TARGET,&probe);
            hr(dev->CreateRenderTargetView(probe.Get(),nullptr,&probeRT),"probe");
            D3D11_TEXTURE2D_DESC desc{}; probe->GetDesc(&desc);
            desc.Usage=D3D11_USAGE_STAGING;desc.BindFlags=0;desc.CPUAccessFlags=D3D11_CPU_ACCESS_READ;
            for(auto &t: staging)hr(dev->CreateTexture2D(&desc,nullptr,&t),"staging");
        }
#endif
            PlaybackPriority playbackPriority;
            constexpr DWORD highResolution = 0x00000002;
            const std::unique_ptr<void, decltype(&CloseHandle)> timer(
                CreateWaitableTimerExW(nullptr, nullptr, highResolution, TIMER_MODIFY_STATE | SYNCHRONIZE),
                CloseHandle);
            const auto precisionWindow = std::max<int64_t>(1, frequency / 1500);
            int64_t lastSample = 0;
            int64_t lastDropSample = 0;
            int64_t rendered = 0, lastSequence = 0;
            int reportedPeak = -1;
            int lastImage = -1;
            // On 60/120/180/240 Hz panels let DXGI hold each 60 fps picture
            // for an integer number of refreshes. Other rates use the QPC clock.
            UINT interval = 0;
            int64_t checkDisplay = 0, clockOrigin = 0;
            const std::unique_ptr<void, decltype(&CloseHandle)> capacity(
                swapFlags ? swap->GetFrameLatencyWaitableObject() : nullptr, CloseHandle);
            uint64_t reportedDrops = 0;
            pane::FramePacing pacing(frequency, s.fps, target60 ? 1 : s.factor, target60);
            const auto maxAge = target60 ? frequency * 7 / 20 : frequency / 5;
            const bool trace = GetEnvironmentVariableW(L"PANEVANTA_TRACE_FRAMES", nullptr, 0) != 0;
            while (!stopping) {
                if (swapFlags && qpc() >= checkDisplay) {
                    checkDisplay = qpc() + frequency * 2;
                    MONITORINFOEXW info{};
                    info.cbSize = sizeof(info);
                    DEVMODEW mode{};
                    mode.dmSize = sizeof(mode);
                    interval = 0;
                    if (GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST), &info) &&
                        EnumDisplaySettingsW(info.szDevice, ENUM_CURRENT_SETTINGS, &mode) &&
                        mode.dmDisplayFrequency <= 240 && mode.dmDisplayFrequency % 60 == 0)
                        interval = mode.dmDisplayFrequency / 60;
                }
                bool repaint = false;
                const int index = NextGroup(lastImage, repaint);
                if (index < 0) break;
                lastImage = -1;
                auto& group = groups[index];
#ifdef PANEVANTA_PROFILE
                const auto selected = qpc();
#endif
                const auto readyAt = target60 && !repaint ? group.captured + frequency * (interval ? 10 : 9) / 60 : 0;
                const bool restart = (!target60 && group.still) || group.sequence - lastSequence != 1;
                if (!clockOrigin || restart || repaint) clockOrigin = qpc();
                pacing.start(std::max<int64_t>(qpc(), readyAt), restart);
                RECT size{};
                GetClientRect(hwnd, &size);
                for (int i = 0; i < group.count && !stopping; ++i) {
                    if (interval && capacity && !repaint) {
                        WaitForSingleObject(capacity.get(), 20);
                        if (stopping) break;
                    }
                    if (!group.still && qpc() - group.captured > maxAge) {
                        drops += group.count - i;
                        break;
                    }
#ifdef PANEVANTA_PROFILE
                    const auto wake = qpc();
                    int64_t locked;
#endif
                    {
                        std::lock_guard lock(gpuMutex);
                        // NR shares this context. Protect the entire set-state/draw sequence.
                        ContextGuard context(multi.Get());
#ifdef PANEVANTA_PROFILE
                        locked = qpc();
#endif
                        if (!group.still && qpc() - group.captured > maxAge) {
                            drops += group.count - i;
                            break;
                        }
                        if (size.right && size.bottom && (UINT(size.right) != displayWidth || UINT(size.bottom) != displayHeight)) {
                            Resize(size.right, size.bottom);
                            if (!hdrOutput) reportedPeak = -1;
                        }
                        const int due = pacing.recover(qpc(), i, group.count);
                        if (due > i) {
                            drops += due - i;
                            i = due;
                        }
                        const auto values = Values(hdrFrames, hdrOutput);
                        if (values.peak != lastPresentConstants.peak || values.outputPQ != lastPresentConstants.outputPQ) {
                            ctx->UpdateSubresource(presentConstants.Get(), 0, nullptr, &values, 0, 0);
                            lastPresentConstants = values;
                        }
#ifdef PANE_DIAGNOSTIC
                        if(probe){
                            auto st=staging[tick%6].Get();
                            if(tick>=6){
                              D3D11_MAPPED_SUBRESOURCE mapped{};
                              hr(ctx->Map(st,0,D3D11_MAP_READ,0,&mapped),"probe map");
                              for(int y=0;y<90;y++)dump.write((const char*)mapped.pData+y*mapped.RowPitch,640);
                              ctx->Unmap(st,0);
                            }
                            Draw(probeRT.Get(),present.Get(),160,90,nullptr,group.frames[group.repeatFirst ? 0 : i].view.Get(),presentConstants.Get());
                            ctx->CopyResource(st,probe.Get());++tick;
                        }
#endif
                        Draw(backRT.Get(), present.Get(), displayWidth, displayHeight,
                             nullptr, group.frames[group.repeatFirst ? 0 : i].view.Get(), presentConstants.Get());
                        if (swapFlags) ctx->Flush();
                    }
                    while (!stopping) {
                        const auto now = qpc();
                        // Build one frame of headroom gradually after a seek.
                        const auto lead = interval && capacity && !repaint
                            ? std::min<int64_t>((now - clockOrigin) / 12, frequency / 60) : 0;
                        int64_t left = pacing.deadline() - now - lead;
                        if (left <= 0) break;
                        if (timer && left > frequency / 1000) {
                            LARGE_INTEGER due{};
                            due.QuadPart = -std::max<int64_t>(1, (left - precisionWindow) * 10'000'000 / frequency);
                            if (SetWaitableTimer(timer.get(), &due, 0, nullptr, nullptr, FALSE)) {
                                if (stopEvent) {
                                    HANDLE handles[] = {stopEvent.get(), timer.get()};
                                    const auto ready = WaitForMultipleObjects(2, handles, FALSE, 100);
                                    if (ready == WAIT_OBJECT_0) break;
                                    if (ready == WAIT_OBJECT_0 + 1) continue;
                                } else if (WaitForSingleObject(timer.get(), 100) == WAIT_OBJECT_0) {
                                    continue;
                                }
                            }
                        }
                        if (left > frequency / 400) Sleep(1);
                        else YieldProcessor();
                    }
                    if (stopping) break;
#ifdef PANEVANTA_PROFILE
                    const auto flip = qpc();
#endif
                    auto presented = swap->Present(interval, DXGI_PRESENT_DO_NOT_WAIT);
                    while (presented == DXGI_ERROR_WAS_STILL_DRAWING
                           && (group.still || (!compute && qpc() - group.captured < frequency / 5))) {
                        std::unique_lock lock(queueMutex);
                        if (signal.wait_for(lock, std::chrono::microseconds(std::min(4'000, 1'000'000 / s.fps)),
                                            [&] { return stopping || !pending.empty() || held.due; }))
                            break;
                        lock.unlock();
                        presented = swap->Present(interval, DXGI_PRESENT_DO_NOT_WAIT);
                    }
                    const auto t = qpc();

#ifdef PANEVANTA_PROFILE
                    const auto& src = group.times;
                    if (swapFlags) {
                        DXGI_FRAME_STATISTICS stat{};
                        if (SUCCEEDED(swap->GetFrameStatistics(&stat)))
                            log << "PANE_DISPLAY " << stat.PresentCount << ' ' << stat.PresentRefreshCount << ' ' << stat.SyncRefreshCount << ' ' << stat.SyncQPCTime.QuadPart << '\n';
                    }
                    log << "PANE_STAGE " << group.sequence << ' ' << i << ' ' << group.still << ' '
                        << src.source << ' ' << src.enter << ' ' << src.locked << ' ' << src.prepared << ' '
                        << src.generated << ' ' << selected << ' ' << wake << ' ' << locked << ' ' << flip
                        << ' ' << t << ' ' << presented << '\n';
#endif
                    if (presented == DXGI_ERROR_WAS_STILL_DRAWING) {
                        drops++;
                    } else if (presented != DXGI_STATUS_OCCLUDED) {
                        hr(presented, "DXGI Present");
                        if (group.count == 1) lastImage = index;
                        if (!repaint) ++rendered;
                        if (hdrOutput && s.hdr) {
                            const auto appliedPeak = int(lastPresentConstants.peak);
                            if (reportedPeak != appliedPeak) {
                                log << "PANE_HDR_PEAK " << appliedPeak << std::endl;
                                reportedPeak = appliedPeak;
                            }
                        }
                        if (trace && !repaint) {
                            log << "PANE_FRAME " << t << ' ' << group.sequence << ' ' << i << ' '
                                << group.captured << ' ' << drops.load() << '\n';
                        }
                        if (!repaint && (!lastSample || group.still || t - lastSample >= frequency * 2 / 5)) {
                            double pts = (group.sequence - 1 + i / double(target60 ? group.count : s.factor)) / s.fps;
                            reportedDrops = drops.load();
                            log << "PANE_RENDER " << rendered << ' ' << t << ' ' << std::fixed << std::setprecision(8)
                                << pts << ' ' << reportedDrops << std::endl;
                            lastSample = t;
                        }
                    }
                    pacing.advance(t);
                }
                const auto currentDrops = drops.load();
                if (currentDrops != reportedDrops) {
                    const auto time = qpc();
                    if (time - lastDropSample >= frequency * 2 / 5) {
                        log << "PANE_DROPS " << currentDrops << std::endl;
                        lastDropSample = time;
                        reportedDrops = currentDrops;
                    }
                }
                lastSequence = group.sequence;
                {
                    std::lock_guard lock(queueMutex);
                    available.push_back(index);
                }
            }
        } catch (const std::exception& error) {
            renderError = error.what();
            failed.store(true);
        }
        if (renderFinished) SetEvent(renderFinished.get());
    }
    void Resize(UINT w, UINT h) {
        const bool resized = displayWidth != 0;
        const bool wasHdr = hdrOutput;
        backRT.Reset();
        if (resized) hr(swap->ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, swapFlags), "ResizeBuffers");
        displayWidth = w; displayHeight = h;
        ComPtr<ID3D11Texture2D> back;
        hr(swap->GetBuffer(0, IID_PPV_ARGS(&back)), "Get swapchain buffer");
        hr(dev->CreateRenderTargetView(back.Get(), nullptr, &backRT), "Swapchain render target");
        if (s.displayHdr && hdrFrames) {
            UINT support = 0;
            hdrOutput = SUCCEEDED(swap->CheckColorSpaceSupport(hdrSpace, &support))
                && (support & DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT)
                && SUCCEEDED(swap->SetColorSpace1(hdrSpace));
            if (!hdrOutput) hr(swap->SetColorSpace1(sdrSpace), "Restore SDR swapchain color space");
            if (resized && wasHdr != hdrOutput) {
                log << (hdrOutput ? "Output color space RGB_FULL_G2084_NONE_P2020"
                                  : "Output color space RGB_FULL_G22_NONE_P709") << std::endl;
            }
        }
    }
public:
    Engine(ID3D11Texture2D* texture, HWND window, const Settings& options, bool sourceHdr,
           const wchar_t* sdk, const wchar_t* logPath)
        : s(options), hwnd(window), width(s.sr ? std::max(s.width + 2, (int(s.width * s.scale)) & ~1) : s.width),
          height(s.sr ? std::max(s.height + 2, (int(s.height * s.scale)) & ~1) : s.height),
          hdrInput(sourceHdr && !s.sr && !s.hdr), hdrFrames(s.hdr || hdrInput),
          hdrOutput(s.displayHdr && hdrFrames), hdrPeak(s.peak),
          log(std::filesystem::path(logPath), std::ios::out | std::ios::trunc) {
        LARGE_INTEGER rate; QueryPerformanceFrequency(&rate); frequency = rate.QuadPart;
        target60 = s.factor == 9;
        if (target60) {
            s.factor = maxFrames;
            s.fps = 60;
            for (int i = 2; i < int(groups.size()); ++i) available.push_back(i);
        }
        if (!log) throw std::runtime_error("Could not open the render log");
        texture->GetDevice(&dev);
        dev->GetImmediateContext(&ctx);
        hr(ctx.As(&multi), "D3D11 multithread protection");
        multi->SetMultithreadProtected(TRUE);
        ComPtr<IDXGIDevice> dxgi;
        ComPtr<IDXGIAdapter> adapter;
        ComPtr<IDXGIFactory2> factory;
        hr(dev.As(&dxgi), "DXGI Device");
        hr(dxgi->GetAdapter(&adapter), "Capture adapter");
        hr(adapter->GetParent(IID_PPV_ARGS(&factory)), "DXGI factory");

        if (s.factor > 1) {
            compute = std::make_unique<Compute>();
            compute->Setup(adapter.Get(), s, width, height, sdk, hwnd && !(GetWindowLongPtrW(hwnd,GWL_STYLE)&WS_CHILD));
        }
        // Bytecode is device-independent and survives engine reconfiguration.
        static const auto vertex = Compile("VS", "vs_5_0");
        static const auto ps = Compile("Normalize", "ps_5_0");
        static const auto draw = Compile("Present", "ps_5_0");
        static const auto cvt = Compile("Pack", "cs_5_0");
        hr(dev->CreateVertexShader(vertex->GetBufferPointer(), vertex->GetBufferSize(), nullptr, &vs), "Create vertex shader");
        hr(dev->CreatePixelShader(ps->GetBufferPointer(), ps->GetBufferSize(), nullptr, &normalize), "Create normalization shader");
        hr(dev->CreatePixelShader(draw->GetBufferPointer(), draw->GetBufferSize(), nullptr, &present), "Create present shader");
        hr(dev->CreateComputeShader(cvt->GetBufferPointer(), cvt->GetBufferSize(), nullptr, &pack), "Create packing shader");
        D3D11_SAMPLER_DESC sample{};
        sample.Filter = D3D11_FILTER_MIN_MAG_LINEAR_MIP_POINT;
        sample.AddressU = sample.AddressV = sample.AddressW = D3D11_TEXTURE_ADDRESS_CLAMP;
        sample.MaxLOD = D3D11_FLOAT32_MAX;
        hr(dev->CreateSamplerState(&sample, &sampler), "Create sampler");
        D3D11_BUFFER_DESC constants{};
        constants.ByteWidth = sizeof(Config);
        constants.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
        const auto createConstants = [&](const Config& values, D3D11_USAGE usage, ID3D11Buffer** buffer) {
            constants.Usage = usage;
            const D3D11_SUBRESOURCE_DATA data{ &values, 0, 0 };
            hr(dev->CreateBuffer(&constants, &data, buffer), "Create shader constants");
        };
        createConstants(Values(hdrInput, false), D3D11_USAGE_IMMUTABLE, &normalizeConstants);
        createConstants(Values(hdrFrames, false), D3D11_USAGE_IMMUTABLE, &packConstants);
        lastPresentConstants = Values(hdrFrames, hdrOutput);
        createConstants(lastPresentConstants, D3D11_USAGE_DEFAULT, &presentConstants);
        MakeTexture(s.width, s.height, hdrInput ? DXGI_FORMAT_R10G10B10A2_UNORM : DXGI_FORMAT_B8G8R8A8_UNORM,
                    D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE, &normalized);
        hr(dev->CreateRenderTargetView(normalized.Get(), nullptr, &inputRT), "Normalize target");
        hr(dev->CreateShaderResourceView(normalized.Get(), nullptr, &normalizedView), "Normalize input");
        if (s.sr || s.hdr) {
            MakeTexture(width, height, s.hdr ? DXGI_FORMAT_R10G10B10A2_UNORM : DXGI_FORMAT_B8G8R8A8_UNORM,
                        D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE, &processed);
            hr(dev->CreateShaderResourceView(processed.Get(), nullptr, &processedView), "Video processor view");
            vpp.Setup(dev.Get(), ctx.Get(), normalized.Get(), processed.Get(), s);
        }
        if (compute) {
            for (auto& f : pair) MakeFrame(f, true, true);
        }
        // File export reads anchors directly from the CUDA pair. Only the
        // non-interpolated path needs one output slot. No presentation queue.
        if (!hwnd) {
            if (!compute) MakeFrame(groups[0].frames[0], true, false);
            return;
        }
        for (int index : available) {
            auto& group = groups[index];
            for (int i = 0; i < (target60 ? 1 : s.factor); ++i)
                MakeFrame(group.frames[i], !compute, i > 0);
        }
        RECT size{};
        GetClientRect(hwnd, &size);
        DXGI_SWAP_CHAIN_DESC1 desc{};
        desc.Width = std::max(1L, size.right); desc.Height = std::max(1L, size.bottom);
        desc.Format = hdrOutput ? DXGI_FORMAT_R10G10B10A2_UNORM : DXGI_FORMAT_B8G8R8A8_UNORM;
        desc.SampleDesc.Count = 1;
        desc.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
        desc.BufferCount = 3;
        desc.Scaling = DXGI_SCALING_STRETCH;
        desc.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
        ComPtr<IDXGISwapChain1> chain;
        if (target60 && (GetWindowLongPtrW(hwnd,GWL_STYLE)&WS_CHILD)) {
            desc.BufferCount = 4;
            desc.Flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT;
            if (SUCCEEDED(factory->CreateSwapChainForHwnd(dev.Get(), hwnd, &desc, nullptr, nullptr, &chain)))
                swapFlags = desc.Flags;
            else { desc.Flags = 0; desc.BufferCount = 3; }
        }
        if (!chain) hr(factory->CreateSwapChainForHwnd(dev.Get(), hwnd, &desc, nullptr, nullptr, &chain), "Create Panevanta swapchain");
        hr(chain.As(&swap), "Query DXGI SwapChain3");
        if (swapFlags) swap->SetMaximumFrameLatency(3);
        if(GetWindowLongPtrW(hwnd,GWL_STYLE)&WS_CHILD){
            factory->MakeWindowAssociation(GetAncestor(hwnd,GA_ROOT),DXGI_MWA_NO_ALT_ENTER|DXGI_MWA_NO_WINDOW_CHANGES);
        }
        Resize(desc.Width, desc.Height);
        log << "Panevanta native D3D11/CUDA " << width << "x" << height << std::endl;
        if (s.sr) log << "NVIDIA RTX Super Resolution enabled." << std::endl;
        if (s.hdr) log << "NVIDIA RTX Video HDR enabled. Target peak: " << s.peak << " nits." << std::endl;
        if (hdrOutput) log << "Output color space RGB_FULL_G2084_NONE_P2020" << std::endl;
        output = std::thread(&Engine::RenderLoop, this);
    }
    void Check() {
        if (failed.load()) throw std::runtime_error(renderError);
    }
    void SetHdrPeak(int value) {
        {
            std::lock_guard lock(queueMutex);
            if (hdrPeak.exchange(value, std::memory_order_relaxed) == value) return;
        }
        signal.notify_one();
    }
    void Submit(ID3D11Texture2D* texture, int64_t sequence, int64_t captured) {
        Check();
        if (target60 && !animationOrigin) animationOrigin = captured;
        auto tick60 = [&](int64_t time) { return ((time - animationOrigin) * 60 + frequency / 2) / frequency; };
        // Reuse the original GPU view across a cut or an exact held frame.
        const bool repeatFirst = sceneCut || (exactAnchor && submittedAnchor);
        submittedAnchor = matchesAnchor;
        int outputCount = s.factor;
#ifdef PANEVANTA_PROFILE
        SubmitTimes times{captured, qpc(), 0, 0, 0};
#endif
        int index = -1;
        pane::HeldImage previous;
        bool generation = false;
        {
            std::lock_guard lock(queueMutex);
            previous = std::exchange(held, {});
            // Keep the last displayed drawing across idle periods. Reuse its GPU
            // slot for one short transition without replaying the entire pause.
            auto idle = std::exchange(resumeImage, {});
            if(target60 && !previous.due && idle.canInterpolate(sequence,captured)) {
                previous=idle;
                previous.captured=std::max<int64_t>(idle.captured,captured-frequency/12);
            }
            if (previous.due && qpc() - previous.captured > frequency / 5) {
                ++drops;
                previous = {};
            }
            if (!compute || previous.due) {
                generation = previous.canInterpolate(sequence, captured);
                if (target60 && generation) {
                    const auto count = tick60(captured) - tick60(previous.captured);
                    generation = count >= 2 && count <= maxFrames;
                    if (generation) outputCount = int(count);
                }
                if (!pending.empty() && (!target60 || available.empty())) {
                    index = pending.back();
                    pending.pop_back();
                    drops += groups[index].count;
                } else if (!available.empty()) {
                    index = available.front(); available.pop_front();
                } else {
                    drops += generation ? outputCount : 1;
                }
            }
            // Borrow idle interpolation buffers before allocating another one.
            // The active consumer and the pending queue are never donors.
            if (target60 && generation && !repeatFirst && index != -1) {
                for (int i = 1; i < outputCount; ++i) {
                    auto& slotFrame = groups[index].frames[i];
                    if (slotFrame.data) continue;
                    for (int donor : available) {
                        auto& entries = groups[donor].frames;
                        auto found = std::find_if(entries.begin()+1, entries.end(), [](const Frame& f){ return f.data != nullptr; });
                        if (found != entries.end()) {
                            std::swap(slotFrame, *found);
                            break;
                        }
                    }
                }
            }
        }
        if (!compute && index == -1) return;
        {
            std::lock_guard lock(gpuMutex);
            ContextGuard context(multi.Get());
#ifdef PANEVANTA_PROFILE
            times.locked = qpc();
#endif
            if (compute) Prepare(texture, pair[slot]);
            if (index != -1) {
                auto& g = groups[index];
                g.repeatFirst = repeatFirst;
                g.count = generation ? outputCount : 1;
                g.sequence = compute ? previous.sequence : sequence;
                g.captured = compute ? previous.captured : captured;
                // A slow first initialization can leave us with the only
                // frame of a static window. Preserve its real capture time.
                g.still = !compute && sequence == 1;
                if (compute) {
                    ctx->CopyResource(g.frames[0].data.Get(), pair[previous.slot].data.Get());
                } else {
                    Prepare(texture, g.frames[0]);
                }
            }
        }
#ifdef PANEVANTA_PROFILE
        times.prepared = qpc();
#endif
        if (generation && !repeatFirst && index != -1) {
            auto& g = groups[index];
            std::array<CUgraphicsResource, maxFrames - 1> generated;
            for (int i = 1; i < g.count; ++i) {
                if (!g.frames[i].data) MakeFrame(g.frames[i], false, true);
                generated[i - 1] = g.frames[i].cuda;
            }
            compute->Generate(pair[previous.slot].cuda, pair[slot].cuda,
                std::span(generated.data(), g.count - 1), width, height, hdrFrames, target60);
        }
        {
            std::lock_guard lock(queueMutex);
#ifdef PANEVANTA_PROFILE
            times.generated = qpc();
            if (index != -1) groups[index].times = times;
            if (compute) heldTimes = times;
#endif
            if (index != -1) pending.push_back(index);
            if (compute) {
                held = {sequence, captured, target60 ? captured + frequency * 7 / 50 : qpc() + pane::idleDelay(frequency, s.fps), slot};
                slot = 1 - slot;
            }
        }
        signal.notify_one();
    }
    ComPtr<ID3D11Texture2D> fileTarget, planes;
    std::array<ComPtr<ID3D11Texture2D>,2> stagingFrames;
    int queuedFileFrames=0, drainedFileFrames=0;
    ComPtr<ID3D11ComputeShader> encode420;
    ComPtr<ID3D11ShaderResourceView> rgbView;
    ComPtr<ID3D11UnorderedAccessView> planesView;
    ComPtr<ID3D11ComputeShader> compare;
    ComPtr<ID3D11Texture2D> anchorRGB, compareCopy;
    ComPtr<ID3D11ShaderResourceView> anchorView;
    ComPtr<ID3D11Buffer> flag, flagCPU;
    ComPtr<ID3D11UnorderedAccessView> flagView;
    bool sceneCut=false, exactAnchor=false, submittedAnchor=false, matchesAnchor=false;
    bool Changed(ID3D11Texture2D* input,bool motion=false) {
        sceneCut=false;
        exactAnchor=false;
        matchesAnchor=false;
        std::unique_lock lock(gpuMutex);
        ContextGuard context(multi.Get());
        D3D11_TEXTURE2D_DESC d{};
        input->GetDesc(&d);
        if (!compare) {
            const auto cs = Compile(motion?"MotionRGB":"CompareRGB","cs_5_0");
            MakeTexture(d.Width,d.Height,d.Format,D3D11_BIND_SHADER_RESOURCE,&anchorRGB);
            hr(dev->CreateShaderResourceView(anchorRGB.Get(),nullptr,&anchorView),"reference");
            D3D11_BUFFER_DESC b{};
            b.ByteWidth=16; b.BindFlags=D3D11_BIND_UNORDERED_ACCESS;
            hr(dev->CreateBuffer(&b,nullptr,&flag),"flag");
            D3D11_UNORDERED_ACCESS_VIEW_DESC u{};
            u.ViewDimension=D3D11_UAV_DIMENSION_BUFFER; u.Format=DXGI_FORMAT_R32_UINT; u.Buffer.NumElements=4;
            hr(dev->CreateUnorderedAccessView(flag.Get(),&u,&flagView),"flag view");
            b.BindFlags=0; b.Usage=D3D11_USAGE_STAGING; b.CPUAccessFlags=D3D11_CPU_ACCESS_READ;
            hr(dev->CreateBuffer(&b,nullptr,&flagCPU),"readback flag");
            hr(dev->CreateComputeShader(cs->GetBufferPointer(),cs->GetBufferSize(),nullptr,&compare),"compare");
            ctx->CopyResource(anchorRGB.Get(),input);
            return true;
        }
        ComPtr<ID3D11ShaderResourceView> view;
        if (!(d.BindFlags & D3D11_BIND_SHADER_RESOURCE)) {
            if (!compareCopy) MakeTexture(d.Width,d.Height,d.Format,D3D11_BIND_SHADER_RESOURCE,&compareCopy);
            ctx->CopyResource(compareCopy.Get(),input);
            input=compareCopy.Get();
        }
        hr(dev->CreateShaderResourceView(input,nullptr,&view),"input");
        UINT zero[4]{};
        ctx->ClearUnorderedAccessViewUint(flagView.Get(),zero);
        ID3D11ShaderResourceView* views[]={view.Get(),anchorView.Get()};
        ctx->CSSetShader(compare.Get(),nullptr,0);
        ctx->CSSetShaderResources(0,2,views);
        ctx->CSSetUnorderedAccessViews(0,1,flagView.GetAddressOf(),nullptr);
        ctx->Dispatch((d.Width+15)/16,(d.Height+15)/16,1);
        ID3D11ShaderResourceView* empty[2]{};
        ID3D11UnorderedAccessView* none=nullptr;
        ctx->CSSetShaderResources(0,2,empty);
        ctx->CSSetUnorderedAccessViews(0,1,&none,nullptr);
        ctx->CSSetShader(nullptr,nullptr,0);
        ctx->CopyResource(flagCPU.Get(),flag.Get());
        D3D11_MAPPED_SUBRESOURCE m{};
        if (motion) {
            // A busy GPU is not evidence of a repeated drawing. Never block the presenter on readback.
            ctx->Flush();
            auto limit=qpc()+frequency/400;
            for (;;) {
                HRESULT result=ctx->Map(flagCPU.Get(),0,D3D11_MAP_READ,D3D11_MAP_FLAG_DO_NOT_WAIT,&m);
                if(result!=DXGI_ERROR_WAS_STILL_DRAWING) {hr(result,"map motion");break;}
                if(qpc()>=limit){ctx->CopyResource(anchorRGB.Get(),input);return true;}
                multi->Leave();
                lock.unlock();
                SwitchToThread();
                lock.lock();
                multi->Enter();
            }
        } else hr(ctx->Map(flagCPU.Get(),0,D3D11_MAP_READ,0,&m),"map flag");
        UINT score=*static_cast<UINT*>(m.pData);
        sceneCut=motion && static_cast<UINT*>(m.pData)[1]>30ull*((d.Width+15)/16)*((d.Height+15)/16);
        const UINT blocks=((d.Width+15)/16)*((d.Height+15)/16);
        bool changed=motion ? (score>std::max(1u,blocks/90) ||
            static_cast<UINT*>(m.pData)[2]>std::max(2u,blocks/24)) : score!=0;
        exactAnchor = motion && static_cast<UINT*>(m.pData)[3]==0;
        matchesAnchor = exactAnchor || changed;
        ctx->Unmap(flagCPU.Get(),0);
        if(changed) ctx->CopyResource(anchorRGB.Get(),input);
        return changed;
    }
    int fileCount = 0;
    UINT fileW = 0, fileH = 0;
    void FileFrame(ID3D11Texture2D* input, int count, int index, UINT w, UINT h, unsigned char* dst, size_t bytes) {
        const bool video=!(w%2 || h%2) && bytes==size_t(w)*h*3*(hdrOutput?2:1)/2;
        const size_t row = size_t(w) * (hdrOutput ? 2 : 1)*(video?1:4);
        const UINT rows=video?h+h/2:h;
        if (hwnd || !dst || !w || !h || w>8192 || h>8192 || bytes!=row*rows || (fileTarget && video!=bool(planes)))
            throw std::runtime_error("Invalid export target");
        auto& frames = groups[0].frames;
        if (!fileTarget) {
            fileW=w; fileH=h;
            MakeTexture(w,h,hdrOutput ? DXGI_FORMAT_R16G16B16A16_UNORM : DXGI_FORMAT_R8G8B8A8_UNORM,
                        D3D11_BIND_RENDER_TARGET|D3D11_BIND_SHADER_RESOURCE,&fileTarget);
            hr(dev->CreateRenderTargetView(fileTarget.Get(),nullptr,&backRT),"Export view");
            D3D11_TEXTURE2D_DESC d{};
            if(video) {
                static const auto cs=Compile("Encode420","cs_5_0");
                hr(dev->CreateComputeShader(cs->GetBufferPointer(),cs->GetBufferSize(),nullptr,&encode420),"YUV shader");
                MakeTexture(w,rows,hdrOutput?DXGI_FORMAT_R16_UINT:DXGI_FORMAT_R8_UINT,D3D11_BIND_UNORDERED_ACCESS,&planes);
                hr(dev->CreateShaderResourceView(fileTarget.Get(),nullptr,&rgbView),"RGB source");
                hr(dev->CreateUnorderedAccessView(planes.Get(),nullptr,&planesView),"YUV view");
                planes->GetDesc(&d);
            } else fileTarget->GetDesc(&d);
            d.Usage=D3D11_USAGE_STAGING; d.BindFlags=0; d.CPUAccessFlags=D3D11_CPU_ACCESS_READ;
            hr(dev->CreateTexture2D(&d,nullptr,&stagingFrames[0]),"Export readback");
        }
        if (fileW!=w || fileH!=h) throw std::runtime_error("Export size changed");
        if (input) {
            if (count<1 || count>16 || (count>1 && (!fileCount || !compute)))
                throw std::runtime_error("Invalid interpolation interval");
            int prior=slot;
            slot=1-slot;
            Prepare(input,compute ? pair[slot] : frames[0]);
            if (count>1 && count<=maxFrames) {
                std::array<CUgraphicsResource,maxFrames-1> outputs{};
                for(int i=1;i<count;++i) {
                    if(!frames[i].data) MakeFrame(frames[i],false,true);
                    outputs[i-1]=frames[i].cuda;
                }
                compute->Generate(pair[prior].cuda,pair[slot].cuda,std::span(outputs.data(),count-1),width,height,hdrFrames,true);
            }
            fileCount=count;
            queuedFileFrames=drainedFileFrames=0;
            if (count>1 && !stagingFrames[1]) {
                D3D11_TEXTURE2D_DESC desc{};
                stagingFrames[0]->GetDesc(&desc);
                // A second staging texture is optional under VRAM pressure.
                dev->CreateTexture2D(&desc,nullptr,&stagingFrames[1]);
            }
        }
        if(drainedFileFrames>=fileCount || index!=(drainedFileFrames+1)%fileCount)
            throw std::runtime_error("Invalid export index");
        const int depth=stagingFrames[1] ? 2 : 1;
        // Submit the next draw and transfer before waiting for the oldest copy.
        while (queuedFileFrames<fileCount && queuedFileFrames-drainedFileFrames<depth) {
        auto& readback=stagingFrames[queuedFileFrames%depth];
        index=(++queuedFileFrames)%fileCount;
        // Long export intervals use the SDK's explicit time mode and one reusable output.
        if (fileCount > maxFrames && index > 0) {
            if (!frames[1].data) MakeFrame(frames[1],false,true);
            compute->Generate(pair[1-slot].cuda,pair[slot].cuda,std::span(&frames[1].cuda,1),
                              width,height,hdrFrames,true,float(index)/fileCount);
            index=1;
        }
        auto& frame = (compute && index==0) ? pair[slot] : frames[index];
        Draw(backRT.Get(),present.Get(),w,h,nullptr,frame.view.Get(),presentConstants.Get());
        if(video) {
            ctx->OMSetRenderTargets(0,nullptr,nullptr);
            ctx->CSSetShader(encode420.Get(),nullptr,0);
            ctx->CSSetShaderResources(0,1,rgbView.GetAddressOf());
            ctx->CSSetConstantBuffers(0,1,presentConstants.GetAddressOf());
            ctx->CSSetUnorderedAccessViews(1,1,planesView.GetAddressOf(),nullptr);
            ctx->Dispatch((w+31)/32,(h+31)/32,1);
            ID3D11ShaderResourceView* empty=nullptr;
            ID3D11UnorderedAccessView* none=nullptr;
            ctx->CSSetShaderResources(0,1,&empty);
            ctx->CSSetUnorderedAccessViews(1,1,&none,nullptr);
            ctx->CopyResource(readback.Get(),planes.Get());
        } else ctx->CopyResource(readback.Get(),fileTarget.Get());
        }
        auto& readback=stagingFrames[drainedFileFrames++%depth];
        D3D11_MAPPED_SUBRESOURCE map{};
        hr(ctx->Map(readback.Get(),0,D3D11_MAP_READ,0,&map),"Read export frame");
        for(UINT y=0;y<rows;++y) std::memcpy(dst+y*row,static_cast<unsigned char*>(map.pData)+size_t(y)*map.RowPitch,row);
        ctx->Unmap(readback.Get(),0);
    }
    ~Engine() {
        {
            std::lock_guard lock(queueMutex);
            stopping.store(true);
        }
        signal.notify_all();
        if (stopEvent) SetEvent(stopEvent.get());
        if (output.joinable()) {
            // Present may be waiting on a synchronous message to the thread
            // that owns the device/window. Keep servicing sends during stop.
            if (renderFinished) {
                const HANDLE done = renderFinished.get();
                while (MsgWaitForMultipleObjectsEx(1, &done, INFINITE, QS_SENDMESSAGE,
                                                  MWMO_INPUTAVAILABLE) == WAIT_OBJECT_0 + 1) {
                    MSG msg{};
                    PeekMessageW(&msg, nullptr, 0, 0, PM_NOREMOVE | PM_QS_SENDMESSAGE);
                }
            }
            output.join();
        }
        ContextGuard context(multi.Get());
        backRT.Reset();
        swap.Reset();
        ctx->ClearState();
        ctx->Flush();
    }
};

static void errorText(char* message, size_t length, const std::exception& error) {
    if (message && length) std::snprintf(message, length, "%s", error.what());
}

extern "C" __declspec(dllexport) HRESULT PaneCreateCaptureDevice(ID3D11Device** device) {
    ComPtr<IDXGIFactory1> factory;
    HRESULT result = CreateDXGIFactory1(IID_PPV_ARGS(&factory));
    if (FAILED(result)) return result;
    HRESULT deviceError = DXGI_ERROR_NOT_FOUND;
    for (UINT number = 0; ; ++number) {
        ComPtr<IDXGIAdapter1> adapter;
        result = factory->EnumAdapters1(number, &adapter);
        if (result == DXGI_ERROR_NOT_FOUND) return deviceError;
        if (FAILED(result)) return result;
        DXGI_ADAPTER_DESC1 description{};
        if (SUCCEEDED(adapter->GetDesc1(&description)) && description.VendorId == 0x10de &&
            !(description.Flags & DXGI_ADAPTER_FLAG_SOFTWARE)) {
            result = D3D11CreateDevice(adapter.Get(), D3D_DRIVER_TYPE_UNKNOWN, nullptr,
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                nullptr, 0, D3D11_SDK_VERSION, device, nullptr, nullptr);
            if (SUCCEEDED(result)) return result;
            deviceError = result;
        }
    }
}

extern "C" __declspec(dllexport) void* PaneCreateCalibrated(ID3D11Texture2D* texture, HWND window,
    const Settings* settings, int sourceHdr, const wchar_t* sdk, const wchar_t* log, char* message, size_t length) {
    auto options = *settings;
    options.hdr = options.hdr && options.displayHdr;
    try {
        if (options.fps <= 0) throw std::runtime_error("Invalid input frame rate");
        if (options.factor < 1 || options.factor > 9) throw std::runtime_error("Invalid frame multiplier");
        return new Engine(texture, window, options, sourceHdr != 0, sdk, log);
    }
    catch (const std::exception& error) { errorText(message, length, error); return nullptr; }
}
extern "C" __declspec(dllexport) void* PaneCreate(ID3D11Texture2D* texture, HWND window,
    const Settings* settings, const wchar_t* sdk, const wchar_t* log, char* message, size_t length) {
    auto options = *settings;
    if (options.hdr && options.peak <= 0) options.peak = 400;
    return PaneCreateCalibrated(texture, window, &options, options.displayHdr, sdk, log, message, length);
}
extern "C" __declspec(dllexport) int PaneSubmit(Engine* engine, ID3D11Texture2D* texture,
    int64_t sequence, int64_t captured, char* message, size_t length) {
    try { if (texture) engine->Submit(texture, sequence, captured); else engine->Check(); return 1; }
    catch (const std::exception& error) { errorText(message, length, error); return 0; }
}
extern "C" __declspec(dllexport) int PaneMotion(Engine* engine,ID3D11Texture2D* texture) {
    try { return engine->Changed(texture,true)?1:0; } catch (...) { return -1; }
}
extern "C" __declspec(dllexport) int PaneChanged(Engine* engine,ID3D11Texture2D* texture) {
    try { return engine->Changed(texture)?1:0; } catch (...) { return -1; }
}
extern "C" __declspec(dllexport) int PaneFileFrame(Engine* engine,ID3D11Texture2D* texture,int count,int index,UINT w,UINT h,unsigned char* data,size_t bytes,char* message,size_t length) {
    try { engine->FileFrame(texture,count,index,w,h,data,bytes); return 1; }
    catch(const std::exception& error){ errorText(message,length,error);return 0; }
}
extern "C" __declspec(dllexport) void PaneDestroy(Engine* engine) { delete engine; }
extern "C" __declspec(dllexport) void PaneSetHdrPeak(Engine* engine, int peak) { engine->SetHdrPeak(peak); }
