#pragma once
#include <array>
#include <cstdint>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
namespace detail {
inline constexpr auto FrameCrcTable=[] {
    std::array<std::uint16_t,256> table{};
    for(unsigned i=0;i<table.size();++i) {
        unsigned value=i<<8;
        for(unsigned b=0;b<8;++b)value=((value<<1)^((value&0x8000)?0x8005:0))&0xffff;
        table[i]=std::uint16_t(value);
    }
    return table;
}();
}
// crc_calcfwd 0x3931CC processes native 16-bit words high byte first.
// The portable input is the original wire byte order, with no word swapping.
inline std::uint16_t ForwardCrc(std::span<const std::uint8_t> bytes) {
    if(bytes.size()%2)throw std::invalid_argument("CRC input must contain complete words");
    std::uint16_t crc=0;
    for(auto byte:bytes)crc=std::uint16_t((unsigned(crc)<<8)|byte)^detail::FrameCrcTable[crc>>8];
    return crc;
}
// The E-AC-3 caller excludes the sync word and includes the final CRC word.
inline bool VerifyFrameCrc(std::span<const std::uint8_t> bytes) {
    if(bytes.size()<6 || bytes.size()%2 || bytes[0]!=0x0b || bytes[1]!=0x77)return false;
    const auto expected=2u*(1u+((bytes[2]&7u)*256u+bytes[3]));
    return bytes.size()==expected && ForwardCrc(bytes.subspan(2))==0;
}
}
