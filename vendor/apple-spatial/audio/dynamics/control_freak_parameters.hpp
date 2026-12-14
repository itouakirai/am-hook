#pragma once
#include "../../src/runtime_config.hpp"
#include "../assets_io/apple_asset.hpp"
#include <algorithm>
#include <array>
#include <bit>
#include <cmath>
#include <optional>
#include <span>
#include <vector>
namespace MagicAapSpatial {
// Global AU parameters 0..8 map directly to the first nine DSP fields in
// ControlFreak's hierarchical metadata (0x682B50, 0x682B60, 0x682DA0).
struct AppleLimiterParameters {
    float thresholdDb=0,minFastGainDb=10,releaseMs=1,lookaheadMs=.7f;
    bool truePeak=true;
    static AppleLimiterParameters Load(const std::filesystem::path& path) {
        const auto plist=ReadBinaryPlist(ReadAsset(path));const auto& bytes=plist.At("data").data;
        const auto be=[&](std::size_t p) {
            if(p+4>bytes.size())throw std::runtime_error("Truncated limiter preset");
            return std::uint32_t(bytes[p])<<24|std::uint32_t(bytes[p+1])<<16|
                   std::uint32_t(bytes[p+2])<<8|std::uint32_t(bytes[p+3]);
        };
        if(bytes.size()!=1596||be(0)!=0||be(4)!=0||be(8)!=9)
            throw std::runtime_error("Unsupported limiter preset layout");
        std::array<float,9> p{};std::array<bool,9> seen{};
        for(std::size_t at=12;at<84;at+=8) {
            const auto id=be(at);const float value=std::bit_cast<float>(be(at+4));
            if(id>=9||seen[id]||!std::isfinite(value))throw std::runtime_error("Invalid limiter parameter");
            p[id]=value;seen[id]=true;
        }
        // This port supports the supplied global mode; per-channel group
        // presets are not used by this linked detector stage.
        if(p[0]!=0||p[1]!=0||p[2]!=0||p[8]!=0||p[3]<-6||p[3]>6||p[4]<0||p[4]>40
           ||p[5]<0||p[5]>20||(p[6]!=0&&p[6]!=1)||p[7]<.1f||p[7]>1)
            throw std::runtime_error("Unsupported limiter mode");
        return {p[3],p[4],p[5],p[7],p[6]>=.5f};
    }
};


}
