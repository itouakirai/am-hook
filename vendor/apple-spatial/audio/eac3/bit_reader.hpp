#pragma once
#include <cstdint>
#include <span>
#include <stdexcept>

namespace MagicAapSpatial::Eac3 {
// Network-order syntax reader. Portable bounds errors replace native traps.
class BitReader {
    std::span<const std::uint8_t> bytes_;
    std::size_t position_;
public:
    explicit BitReader(std::span<const std::uint8_t> bytes,std::size_t offset=0)
        :bytes_(bytes),position_(offset) {
        if(offset/8>bytes.size() || (offset/8==bytes.size() && offset%8))
            throw std::invalid_argument("E-AC-3 bit offset out of range");
    }
    std::size_t Position()const{return position_;}
    std::span<const std::uint8_t> Bytes()const{return bytes_;}
    void Skip(std::size_t count) {
        if(count>bytes_.size()*8-position_)throw std::invalid_argument("Truncated E-AC-3 syntax");
        position_+=count;
    }
    unsigned Read(unsigned count) {
        if(count>32 || count>bytes_.size()*8-position_)
            throw std::invalid_argument("Truncated E-AC-3 syntax");
        unsigned value=0;
        while(count--) {value=(value<<1)|((bytes_[position_/8]>>(7-position_%8))&1);++position_;}
        return value;
    }
};
}
