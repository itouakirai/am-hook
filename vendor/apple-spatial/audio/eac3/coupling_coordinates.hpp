#pragma once
#include "bit_reader.hpp"
#include <array>

namespace MagicAapSpatial::Eac3 {
struct CouplingCoordinate {
    std::int16_t exponent{},mantissa{};
    bool operator==(const CouplingCoordinate&)const=default;
};
struct CouplingCoordinateChannel {
    bool participating{},newCoordinates{};
    std::array<CouplingCoordinate,18> coordinates{};
};
struct CouplingCoordinateState {
    bool coupling{};
    unsigned startBand{},endBand{},master{};
    std::array<std::int16_t,18> joined{};
    std::array<CouplingCoordinateChannel,6> channels{};
};
// unpcplco 0x37C418. This parses ordinary coupling coordinates, not enhanced
// coupling, band strategy, or the application of coordinates to mantissas.
inline int UnpackCouplingCoordinates(BitReader& bits,unsigned block,unsigned channel,
    CouplingCoordinateState& state,const CouplingCoordinateState* previous) {
    if(channel>=state.channels.size() || state.startBand>state.endBand || state.endBand>18)
        throw std::invalid_argument("Invalid coupling coordinate range");
    auto& current=state.channels[channel];
    if(current.newCoordinates) {
        state.master=bits.Read(2);
        const unsigned masterExponent=3*state.master;
        for(unsigned band=state.startBand;band<state.endBand;++band) {
            if(state.joined[band]) {
                if(band==0)throw std::invalid_argument("Coupling band zero cannot join a previous band");
                current.coordinates[band]=current.coordinates[band-1];
            } else {
                const auto exponent=bits.Read(4),mantissa=bits.Read(4);
                current.coordinates[band]={std::int16_t(exponent+masterExponent),
                    std::int16_t(exponent==15?mantissa<<11:(mantissa<<10)|0x4000)};
            }
        }
        return 0;
    }
    if(block && previous && (previous->coupling || !state.coupling) &&
        (previous->channels[channel].participating || !current.participating) &&
        state.startBand==previous->startBand && state.endBand==previous->endBand) {
        for(unsigned band=state.startBand;band<state.endBand;++band)
            if(state.joined[band]!=previous->joined[band])return -4099;
        return 0;
    }
    return 4108;
}
}
