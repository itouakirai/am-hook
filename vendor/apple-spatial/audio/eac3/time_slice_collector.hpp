#pragma once
#include "time_slice_history.hpp"
#include <optional>
#include <stdexcept>
#include <utility>
#include <vector>

namespace MagicAapSpatial::Eac3 {
struct EncodedSubstreamFrame {
    std::vector<std::uint8_t> bytes;
    // Identity is absent only when the header parser could not recover it.
    struct Identity {std::uint16_t type{},id{};};
    std::optional<Identity> identity;
    unsigned sampleRate{},blocks{};
    bool headerValid=true,coherent=true;
    std::uint64_t sourceIndex{}; // Opaque origin retained with lookahead.
};
struct EncodedTimeSlice {
    struct Program {
        std::optional<EncodedSubstreamFrame> independent;
        std::array<std::optional<EncodedSubstreamFrame>,TimeSliceHistory::ProgramCount> dependent;
    };
    std::array<Program,TimeSliceHistory::ProgramCount> programs;
    bool valid=true;
};
// Ownership counterpart of addframe/tsinit. Parsing, CRC policy and container
// presentation metadata are external. A second independent-zero frame is
// lookahead, never a second interval inside the group being returned.
class TimeSliceCollector {
    TimeSliceHistory history_;
    EncodedTimeSlice current_;
    std::optional<EncodedSubstreamFrame> lookahead_;
    unsigned program_=0;
    bool ready_=false,hasFrames_=false;
    void Invalidate() {
        history_={};current_={};current_.valid=false;ready_=true;hasFrames_=true;
    }
    void CheckCoherence() {
        const auto& primary=current_.programs[0].independent;
        if(!primary)return;
        const auto check=[&](std::optional<EncodedSubstreamFrame>& frame) {
            if(frame)frame->coherent=!primary->headerValid || !frame->headerValid ||
                (primary->sampleRate==frame->sampleRate && primary->blocks==frame->blocks);
        };
        for(auto& p:current_.programs){check(p.independent);for(auto& d:p.dependent)check(d);}
    }
public:
    // Returns a native history status; UnknownIdentity invalidates this slice
    // when no previous group can identify a malformed header.
    TimeSliceHistory::Status Push(EncodedSubstreamFrame frame) {
        if(ready_)throw std::logic_error("Take the completed E-AC-3 time slice before adding input");
        if(!frame.identity) {
            EncodedSubstreamFrame::Identity identity;
            const auto status=history_.Estimate(identity.type,identity.id);
            if(status!=TimeSliceHistory::Ok){Invalidate();return status;}
            frame.identity=identity;frame.headerValid=false;
        }
        const auto [type,id]=*frame.identity;
        if(type==0 && id==0 && current_.programs[0].independent) {
            lookahead_=std::move(frame);ready_=true;CheckCoherence();return TimeSliceHistory::Ok;
        }
        const auto status=history_.Record(type,id);
        if(status!=TimeSliceHistory::Ok){Invalidate();return status;}
        if(type==0){program_=id;current_.programs[id].independent=std::move(frame);}
        else current_.programs[program_].dependent[id]=std::move(frame);
        hasFrames_=true;
        return TimeSliceHistory::Ok;
    }
    bool Ready()const noexcept{return ready_;}
    // Container EOF may drain a final complete group without fabricating a
    // following frame. Partial compressed frames must be rejected upstream.
    bool Finish() {
        if(!hasFrames_)return false;
        ready_=true;CheckCoherence();return true;
    }
    EncodedTimeSlice Take() {
        if(!ready_)throw std::logic_error("E-AC-3 time slice is incomplete");
        auto result=std::move(current_);current_={};ready_=hasFrames_=false;program_=0;
        history_.previous=history_.current;history_.current.fill(0);
        if(lookahead_) {
            auto frame=std::move(*lookahead_);lookahead_.reset();
            if(Push(std::move(frame))!=TimeSliceHistory::Ok)
                throw std::logic_error("E-AC-3 lookahead identity is inconsistent");
        }
        return result;
    }
};
}
