#pragma once
#include "../compressed_frame_source.hpp"
#include "time_slice_collector.hpp"
#include "frame_crc.hpp"
#include <map>
#include <memory>

namespace MagicAapSpatial::AppleAtmos {
class Eac3TimeSliceSource final:public CompressedFrameSource {
    std::unique_ptr<CompressedFrameSource> input_;
    Eac3::TimeSliceCollector collector_;
    std::map<std::uint64_t,std::vector<PresentationDiscard>> presentation_;
    std::vector<PresentationDiscard> discards_;
    std::vector<std::size_t> frameSizes_;
    std::uint64_t nextIndex_=0;
    bool ended_=false;
public:
    explicit Eac3TimeSliceSource(std::unique_ptr<CompressedFrameSource> input):input_(std::move(input)) {
        if(!input_)throw std::invalid_argument("E-AC-3 time-slice source missing");
    }
    std::span<const PresentationDiscard> Discards()const override{return discards_;}
    std::span<const std::size_t> FrameSizes()const override{return frameSizes_;}
    bool Next(std::vector<std::uint8_t>& bytes)override {
        discards_.clear();frameSizes_.clear();bytes.clear();
        while(!collector_.Ready()) {
            Eac3::EncodedSubstreamFrame frame;
            if(ended_ || !input_->Next(frame.bytes)) {
                ended_=true;if(!collector_.Finish())return false;break;
            }
            frame.sourceIndex=nextIndex_++;
            const auto directives=input_->Discards();
            if(!directives.empty())presentation_.emplace(frame.sourceIndex,
                std::vector<PresentationDiscard>(directives.begin(),directives.end()));
            const auto& b=frame.bytes;
            frame.headerValid=Eac3::VerifyFrameCrc(b);
            // addframe treats FMI's CRC failure (6) as an unknown identity.
            // Even plausible type/id/rate bits are untrusted in that case;
            // tsh_estimatestreamtypeid assigns the frame from prior masks.
            if(frame.headerValid && b.size()>=6 && b[0]==0x0b && b[1]==0x77 && (b[5]>>3)>=11 && (b[5]>>3)<=16) {
                const unsigned type=b[2]>>6,id=(b[2]>>3)&7;
                if(type>1 || id)throw std::runtime_error("Native JOC supports independent/dependent substream zero only");
                if((b[4]>>6)!=0 || ((b[4]>>4)&3)!=3)
                    throw std::runtime_error("Native JOC requires 48 kHz six-block time slices");
                frame.identity=Eac3::EncodedSubstreamFrame::Identity{std::uint16_t(type),std::uint16_t(id)};
                frame.sampleRate=48000;frame.blocks=6;
            }
            const auto status=collector_.Push(std::move(frame));
            if(status!=Eac3::TimeSliceHistory::Ok)throw std::runtime_error("Invalid or unidentified E-AC-3 time slice");
        }
        auto slice=collector_.Take();
        if(!slice.valid || !slice.programs[0].independent)throw std::runtime_error("E-AC-3 time slice has no independent frame");
        const auto append=[&](const Eac3::EncodedSubstreamFrame& frame) {
            if(!frame.coherent)throw std::runtime_error("Incoherent E-AC-3 time slice");
            frameSizes_.push_back(frame.bytes.size());
            bytes.insert(bytes.end(),frame.bytes.begin(),frame.bytes.end());
            auto it=presentation_.find(frame.sourceIndex);
            if(it!=presentation_.end()) {
                discards_.insert(discards_.end(),it->second.begin(),it->second.end());presentation_.erase(it);
            }
        };
        append(*slice.programs[0].independent);
        if(slice.programs[0].dependent[0])append(*slice.programs[0].dependent[0]);
        return true;
    }
};
}
