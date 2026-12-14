#pragma once
#include <span>
#include <cstdint>
#include <bit>
#include <cmath>
#include <stdexcept>
#include <string>
namespace MagicAapSpatial::AssetDetail {
[[noreturn]] inline void Invalid(const char* reason) { throw std::runtime_error(std::string("Invalid Apple asset: ") + reason); }
inline std::uint64_t Integer(std::span<const std::uint8_t> b, std::size_t offset, std::size_t size, bool big) {
    if (!size || size > 8 || offset > b.size() || size > b.size() - offset) Invalid("integer bounds");
    std::uint64_t value = 0;
    for (std::size_t i = 0; i < size; ++i) value = (value << 8) | b[offset + (big ? i : size - i - 1)];
    return value;
}
inline float Float(std::span<const std::uint8_t> b, std::size_t offset, bool big = false) {
    const float result = std::bit_cast<float>(std::uint32_t(Integer(b, offset, 4, big)));
    if (!std::isfinite(result)) Invalid("nonfinite float");
    return result;
}
}
