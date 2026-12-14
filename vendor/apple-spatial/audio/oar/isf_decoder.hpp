#pragma once
#include "isf_tables.hpp"
#include "oar_gain.hpp"
#include <bit>
#include <vector>

namespace MagicAapSpatial::AppleOar {
// AudioCodecs isf_decoder_*: six intermediate soundfield formats. This is
// the table-driven speaker decoder, not an invented ambisonic transform.
class IsfDecoder {
    unsigned outputs_{};
    std::array<unsigned,4> groups_{};
    std::vector<unsigned> order_;
    std::array<std::vector<float>,6> matrices_;
    void Build(unsigned format) {
        const auto& data=IsfTables::Formats[format];
        const unsigned rows=data.dimensions[4];
        auto& matrix=matrices_[format];matrix.assign(rows*outputs_,0.f);
        unsigned cursor=0;
        const auto columns=[&](const auto& choices,unsigned count) {
            for(unsigned entry=0;entry<choices.size();entry+=3)if(choices[entry]==count) {
                for(unsigned column=choices[entry+1];column<choices[entry+2];++column) {
                    const auto add=[&](bool reverse) {
                        const unsigned speaker=order_.at(cursor++);
                        for(unsigned row=0;row<rows;++row) {
                            const unsigned source=reverse?data.reorder[row]:row;
                            matrix[row*outputs_+speaker]+=std::bit_cast<float>(data.matrix.at(source*73+column));
                        }
                    };
                    add(false);if(IsfTables::Duplicate.at(column))add(true);
                }
                break;
            }
        };
        columns(IsfTables::Front,groups_[0]);cursor-=2;
        columns(IsfTables::Side,groups_[1]);cursor-=2;
        columns(IsfTables::Back,groups_[2]);
        if(groups_[3]) {
            for(unsigned row=data.dimensions[0];row<data.dimensions[0]+data.dimensions[1];++row)
                std::fill_n(matrix.begin()+row*outputs_,outputs_,0.f);
            const auto first=data.dimensions[0]+data.dimensions[1]+data.dimensions[2];
            for(unsigned row=first;row<first+data.dimensions[3];++row)
                std::fill_n(matrix.begin()+row*outputs_,outputs_,0.f);
            columns(IsfTables::Top,groups_[3]);
        }
    }
public:
    explicit IsfDecoder(std::uint64_t speakers):outputs_(std::popcount(speakers)) {
        if(!outputs_ || (speakers>>35))throw std::invalid_argument("Invalid ISF speaker layout");
        const auto present=[&](unsigned id){return unsigned((speakers>>id)&1);};
        groups_={present(2)+2*present(9)+2*present(23),
            present(11)+present(25)+present(4)+present(27)+present(29)+present(6),
            present(8)+2*present(33)+2*present(31),
            present(13)+present(15)+present(17)+present(19)+present(21)};
        for(auto id:IsfTables::SpeakerOrder)if(present(id))order_.push_back(std::popcount(speakers&((1ull<<id)-1)));
    }
    std::vector<float> Gains(unsigned format,unsigned channel,int trimMode,bool bypass,float trimDb,float* appliedTrim=nullptr) {
        if(format>=std::size(IsfTables::Formats))throw std::invalid_argument("Invalid ISF format");
        const auto& data=IsfTables::Formats[format];
        const auto ids=std::span(data.ids).first(data.dimensions[4]);
        const auto found=std::find(ids.begin(),ids.end(),channel);
        if(found==ids.end())throw std::invalid_argument("Invalid ISF signal identity");
        if(matrices_[format].empty())Build(format);
        const unsigned row=unsigned(found-ids.begin());
        const auto first=matrices_[format].begin()+row*outputs_;
        std::vector<float> gains(first,first+outputs_);
        if(appliedTrim)*appliedTrim=1.f;
        if(trimMode!=1 && !bypass) {
            const int front=int(data.dimensions[0]);
            if(front>int(row)) {
                const float distance=float(std::min(int(row),front-int(row)));
                const float edge=std::max(float(front)*0.16666667f,1.f);
                float weight=0;
                if(edge<distance) {
                    const float width=float(front)*0.11111111f;
                    weight=width+edge>=distance?(distance-edge)/width:1.f;
                }
                trimDb*=weight;
            }
            const float trim=TrimPower(trimDb);
            if(appliedTrim)*appliedTrim=trim;
            for(float& value:gains)value=trim*value;
        }
        return gains;
    }
    std::vector<float> RenderGains(unsigned format,unsigned ordinal,int gain,bool active,int trimMode,
        bool bypass,float trimDb,float& bassGain) {
        if(format>=std::size(IsfTables::Formats) || ordinal>=IsfTables::Formats[format].dimensions[4])
            throw std::invalid_argument("Invalid ISF assignment");
        bassGain=0;
        if(!active)return std::vector<float>(outputs_);
        float trim=1;
        auto output=Gains(format,IsfTables::Formats[format].ids[ordinal],trimMode,bypass,trimDb,&trim);
        const float scale=float(gain)*0.000030517578125f;
        for(float& value:output)value=(value*scale)*8.f;
        // ISF returns the trim times object gain, not the vector norm used
        // by point/size/bed panners. OAR uses this for the extracted bass.
        bassGain=trim*(scale*8.f);
        return output;
    }
};
}
