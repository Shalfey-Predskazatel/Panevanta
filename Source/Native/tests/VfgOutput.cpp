// GPU-only regression fixture. Run against current and candidate builds and
// compare each PIXELS line. No desktop capture or display mode change required.
#include "../Engine.cpp"
#include <cstdint>
#include <set>

static std::vector<uint32_t> image(int width, int height, bool pq, int shift) {
    std::vector<uint32_t> values(size_t(width) * height);
    for (int y = 0; y < height; ++y) for (int x = 0; x < width; ++x) {
        const int u = (x + width - shift) % width;
        const bool square = u > width / 4 && u < width / 2 && y > height / 4 && y < height * 3 / 4;
        const unsigned r = square ? 229 : 35 + (u / 4) % 80;
        const unsigned g = square ? 174 : 62 + (y / 4) % 96;
        const unsigned b = ((u / 27 + y / 27) & 1) ? 124 : 56;
        values[size_t(y) * width + x] = pq ? (r << 2) | (g << 12) | (b << 22) | 0xc0000000u
            : b | (g << 8) | (r << 16) | 0xff000000u;
    }
    return values;
}

int wmain(int argc, wchar_t** argv) try {
    if (argc != 8) throw std::runtime_error("sdk width height factor pq quality sampleCount");
    const int width = _wtoi(argv[2]), height = _wtoi(argv[3]), factor = _wtoi(argv[4]),
              quality = _wtoi(argv[6]), n = _wtoi(argv[7]);
    const bool pq = _wtoi(argv[5]) != 0;
    if (width < 320 || width > 4096 || height < 180 || height > 2160 ||
        factor < 2 || factor > 6 || quality < 0 || quality > 2 || n < 1 || n > 1000)
        throw std::runtime_error("Invalid arguments");
    ComPtr<ID3D11Device> device;
    ComPtr<ID3D11DeviceContext> context;
    ComPtr<IDXGIDevice> dxgi;
    ComPtr<IDXGIAdapter> adapter;
    hr(PaneCreateCaptureDevice(&device), "NVIDIA device");
    hr(device.As(&dxgi), "DXGI device");
    hr(dxgi->GetAdapter(&adapter), "DXGI adapter");
    device->GetImmediateContext(&context);
    const int count = factor - 1;
    std::vector<ComPtr<ID3D11Buffer>> buffers(2 + 2 * count);
    std::vector<CUgraphicsResource> resources;
    ComPtr<ID3D11Buffer> staging;
    Compute compute;
    Settings settings{width, height, 30, factor, quality};
    compute.Setup(adapter.Get(), settings, width, height, argv[1]);
    D3D11_BUFFER_DESC d{};
    d.ByteWidth = width * height * 4;
    for (size_t i = 0; i < buffers.size(); ++i) {
        d.BindFlags = D3D11_BIND_SHADER_RESOURCE | (i < 2 ? D3D11_BIND_UNORDERED_ACCESS : 0);
        hr(device->CreateBuffer(&d, nullptr, &buffers[i]), "GPU buffer");
        resources.push_back(compute.Register(buffers[i].Get()));
    }
    d.Usage = D3D11_USAGE_STAGING;
    d.BindFlags = 0;
    d.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    hr(device->CreateBuffer(&d, nullptr, &staging), "Readback buffer");
    const auto length = size_t(width) * height;
    auto generate = [&](int set, bool timed) {
        compute.Generate(resources[set], resources[1 - set],
            std::span(resources.data() + 2 + set * count, count), width, height, pq);
        // For pixel checks, D3D11 must be able to consume the unmapped buffer
        // without an extra producer-side synchronization. Time completed work.
        if (timed) cu(compute.cuStreamSynchronizeP(compute.stream), "CUDA completion");
    };
    for (int frame = 0; frame < 4; ++frame) {
        const int set = frame % 2;
        for (int i = 0; i <= 1; ++i) {
            auto input = image(width, height, pq, 12 * (frame + i));
            context->UpdateSubresource(buffers[i ^ set].Get(), 0, nullptr, input.data(), 0, 0);
        }
        generate(set, false);
        std::set<uint64_t> unique;
        for (int i = 0; i < count; ++i) {
            context->CopyResource(staging.Get(), buffers[2 + set * count + i].Get());
            D3D11_MAPPED_SUBRESOURCE mapped{};
            hr(context->Map(staging.Get(), 0, D3D11_MAP_READ, 0, &mapped), "Map readback");
            const auto* pixels = static_cast<const uint32_t*>(mapped.pData);
            uint64_t hash = 14695981039346656037ull, rgb = hash, signal = 0;
            for (size_t p = 0; p < length; ++p) {
                auto color = pixels[p] & (pq ? 0x3fffffffu : 0x00ffffffu);
                hash = (hash ^ pixels[p]) * 1099511628211ull;
                rgb = (rgb ^ color) * 1099511628211ull;
                signal += color;
            }
            context->Unmap(staging.Get(), 0);
            if (!signal) throw std::runtime_error("Empty output");
            unique.insert(rgb);
            std::printf("PIXELS %d %d %016llx %016llx\n", frame, i, hash, rgb);
        }
        if (unique.size() != size_t(count)) throw std::runtime_error("Repeated interpolated image");
    }
    LARGE_INTEGER frequency{};
    QueryPerformanceFrequency(&frequency);
    std::vector<double> elapsed;
    for (int i = -8; i < n; ++i) {
        const auto before = qpc();
        generate((i + 8) % 2, true);
        if (i >= 0) elapsed.push_back((qpc() - before) * 1000. / frequency.QuadPart);
    }
    std::sort(elapsed.begin(), elapsed.end());
    std::printf("RESULT %dx%d x%d pq=%d quality=%d N=%d median=%.4fms p95=%.4fms\n",
        width, height, factor, int(pq), quality, n, elapsed[n/2], elapsed[(n * 95)/100]);
    return 0;
} catch (const std::exception& error) {
    std::fprintf(stderr, "VFG check failed: %s\n", error.what());
    return 1;
}
