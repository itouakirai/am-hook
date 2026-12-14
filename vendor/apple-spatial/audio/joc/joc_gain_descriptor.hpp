#pragma once
#include <cstdint>

namespace MagicAapSpatial::AppleJoc {
// BED's 12-byte primary gain descriptor. JOC preserves the control and
// reserved words when copying history; its output kernel reads the gain pair.
struct GainDescriptor {
    std::uint32_t control{};
    std::int16_t exponent{};
    std::uint16_t reserved{};
    float mantissa{};
};
static_assert(sizeof(GainDescriptor)==12);
}
