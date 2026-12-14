#pragma once
#include <stdexcept>

namespace MagicAapSpatial::AppleJoc {
enum class EvolutionStatus:unsigned {Present=0,Absent=1,Rejected=2};
struct PacketClassification {
    // ClassifyPacket produces transport decisions 0/5/7. The native adapter
    // may subsequently set 6 for an independently verified parameter-parser
    // failure; JocPcmRecovery handles that without remapping it to absence.
    unsigned inputStatus{};
    bool passJoc{},passCompanion{};
};
// mainprogram_process 0x38C590..0x38C640 and 0x38DE24 onward.
// These are JOC input statuses, not FED transport or parser error codes.
inline PacketClassification ClassifyPacket(bool baseError,EvolutionStatus evolution,bool frameError,
    bool jocPresent,bool companionPresent,unsigned sampleRate,unsigned audioCodingMode,unsigned dependentMask) {
    if(unsigned(evolution)>2)throw std::invalid_argument("Invalid evolution status");
    if(baseError)return {5,false,false};
    if(evolution==EvolutionStatus::Rejected || frameError)return {7,false,false};
    if(evolution==EvolutionStatus::Absent)return {5,false,false};
    if(!jocPresent)return {5,false,companionPresent};
    const bool supported=sampleRate==48000 && audioCodingMode==7 &&
        (dependentMask==0 || dependentMask==6148 || dependentMask==6656 || dependentMask==40976);
    return {supported?0u:7u,true,companionPresent};
}
}
