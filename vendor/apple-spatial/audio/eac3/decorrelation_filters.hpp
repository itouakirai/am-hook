#pragma once
#include <array>
#include <bit>
#include <cstdint>

namespace MagicAapSpatial::Eac3 {
enum class DecorrelationFilter { First, Second };
// Numerator views of decorr_f1/f2, used at BED 0x378F48. The fourth
// numerator coefficient is unity and is implicit in RunSerializedAllpass.
inline constexpr std::array<float,3> DecorrelationCoefficients(DecorrelationFilter filter) {
    constexpr std::array<std::uint32_t,3> first{3200947882u,1019605912u,3183558928u};
    constexpr std::array<std::uint32_t,3> second{1054322349u,1048732836u,1052360940u};
    const auto& words=filter==DecorrelationFilter::First?first:second;
    return {std::bit_cast<float>(words[0]),std::bit_cast<float>(words[1]),std::bit_cast<float>(words[2])};
}
struct DecorrelationFilters {
    std::array<DecorrelationFilter,6> family{};
    std::array<int,6> direction{};
    // BED 0x37671C..0x376788 and 0x37AA74..0x37AAD4. BSI +0xB6 is
    // streamType, verified against the original bitstream-header parser.
    // Some directions retain their prior value, so this is a state update.
    void Update(unsigned codingMode,unsigned outputMode,unsigned streamType) {
        family.fill(DecorrelationFilter::First);
        if(streamType!=0) {
            for(unsigned i=0;i<4;++i)family[i]=DecorrelationFilter::Second;
            direction[0]=1;direction[1]=-1;direction[2]=-1;direction[3]=1;
        } else if(codingMode==2) {
            direction[0]=1;direction[1]=-1;
        } else if(codingMode==7) {
            if(outputMode==2)family[3]=family[4]=DecorrelationFilter::Second;
            direction[0]=1;direction[1]=1;direction[2]=-1;direction[3]=-1;direction[4]=1;
        }
    }
};
}
