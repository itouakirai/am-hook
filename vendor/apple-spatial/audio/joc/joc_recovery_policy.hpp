#pragma once
#include <cstdint>
#include <stdexcept>

namespace MagicAapSpatial::AppleJoc {
inline constexpr unsigned RecoveryBoundaryBlocks=30,ClampedRecoveryBlocks=36;
struct MetadataInputDecision {
    unsigned status{},payloadBytes{};
    bool reuseMetadata{},baseMetadata{},decodeCandidate{},forceDecode{},mapParserErrorToLoss{};
    bool CanDecode(unsigned blocks)const noexcept{return (blocks==6 && decodeCandidate) || forceDecode;}
};
// Entry selection 0x3AA9FC..0x3AAA98 (including 0x3AAE4C..0x3AAE9C).
// Status 7 means retention only while the previous output state is objects.
// In base state it becomes status 5, so the later loss counter resets.
// baseMetadata is sticky here; the downstream parser clears it separately.
inline MetadataInputDecision SelectMetadataInput(bool present,unsigned payloadBytes,
    unsigned status,unsigned previousState,unsigned decoderMode,bool priorBaseMetadata=false) {
    if(status>7 || previousState>2 || decoderMode>2)
        throw std::invalid_argument("Invalid JOC metadata input state");
    if(present && status==0)return {0,payloadBytes,false,priorBaseMetadata,true,false,true};
    if(status==7 && previousState==1)return {7,0,true,priorBaseMetadata,true,false,true};
    if(status==7)status=5;
    const bool base=status==5 && previousState==1;
    const bool force=base && decoderMode==1;
    return {status,0,false,base || priorBaseMetadata,false,force,!force};
}
// Decision block 0x3AAE1C..0x3AB220 inside jocd_process_one_frame.
// These are native internal codes, not FED or public codec error codes.
// The caller supplies the mode already selected by metadata decoding.
struct RecoveryDecision {
    unsigned mode{},reportedStatus{},accumulatedBlocks{};
    bool outputModeFlag{};
    unsigned nextState{};
};
inline RecoveryDecision SelectRecovery(unsigned status,unsigned reportedStatus,
    unsigned previousState,unsigned blocks,unsigned accumulatedBlocks,unsigned initialMode) {
    if(status>7 || previousState>2 || blocks>6 || initialMode>6 ||
        accumulatedBlocks>std::uint32_t(INT32_MAX))
        throw std::invalid_argument("Invalid native JOC recovery state");
    unsigned mode=initialMode,nextBlocks=0;
    if(status==6 || status==7) {
        if(accumulatedBlocks==RecoveryBoundaryBlocks)mode=3;
        else if(accumulatedBlocks>RecoveryBoundaryBlocks)mode=1;
        nextBlocks=(accumulatedBlocks>RecoveryBoundaryBlocks?ClampedRecoveryBlocks:accumulatedBlocks)+blocks;
    }
    if(previousState==1 && status==5)mode=3;
    if(previousState==2 && status==5)mode=1;
    if(previousState==2 && status==0)mode=2;
    if(blocks!=6){mode=6;reportedStatus=7;}
    const bool base=mode!=0 && mode!=2 && mode!=5;
    return {mode,reportedStatus,nextBlocks,base,base?2u:1u};
}
}
