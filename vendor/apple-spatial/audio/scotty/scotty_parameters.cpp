#include "scotty_parameters.hpp"
#include "../assets_io/apple_asset.hpp"
#include <bit>
#include <cmath>
namespace MagicAapSpatial {
namespace {
std::uint32_t Be32(const std::uint8_t* p) {return (std::uint32_t(p[0])<<24)|(std::uint32_t(p[1])<<16)|(std::uint32_t(p[2])<<8)|p[3];}
}
ScottyParameters ScottyParameters::Load(const std::filesystem::path& file) {
    const auto bytes=ReadAsset(file);const auto plist=ReadBinaryPlist(bytes);
    const auto& data=plist.At("data").data;
    if(data.size()!=12+34*8) throw std::runtime_error("Unsupported ScottyUpmixer preset payload");
    ScottyParameters p;std::array<bool,34> seen{};
    for(std::size_t i=12;i<data.size();i+=8) {
        const auto id=Be32(data.data()+i);
        const auto value=std::bit_cast<float>(Be32(data.data()+i+4));
        if(id>=34||seen[id]||!std::isfinite(value)) throw std::runtime_error("Invalid ScottyUpmixer parameter");
        seen[id]=true;p.value[id]=value;
    }
    if(p.value[14]!=4 || p.value[6]!=0 || p.value[2]!=1 || (p.value[4]!=0 && p.value[4]!=2))
        throw std::runtime_error("Unsupported ScottyUpmixer configuration; expected supplied headphone stereo preset");
    return p;
}
}
