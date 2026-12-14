#pragma once
#include "oam.hpp"
#include "oam_tables.hpp"
#include "oam_precision_tables.hpp"
#include "oam_trim.hpp"
#include "oam_headphone.hpp"
#include "oam_description.hpp"
#include "oam_bed.hpp"
#include <optional>
#include <algorithm>
#include <cstdlib>

namespace MagicAapSpatial::AppleOam {
struct SignalAssignment {unsigned type=0,channel=0;};
inline std::vector<SignalAssignment> ApplyAssignment(const ProgramAssignment& p,unsigned capacity) {
    std::vector<SignalAssignment> result;
    const auto append=[&](unsigned type,unsigned channel) {
        if(result.size()>=capacity)throw std::runtime_error("OAM program exceeds capacity");
        result.push_back({type,channel});
    };
    for(auto bed:p.beds)for(unsigned bit=0;bit<17;++bit)if(bed&(1u<<bit))append(0,bit);
    if(p.fieldOrder)for(int i=0;i<Tables::FieldChannels.at(p.fieldOrder-1);++i)append(1,unsigned(i));
    for(unsigned i=0;i<p.dynamicObjects;++i)append(2,0);
    return result;
}
struct ObjectBlock {
    bool inactive=false;
    int gain=0,priority=0;
    std::array<int,3> position{16384,16384,0};
    unsigned zone=0;bool zoneFlag=true;
    unsigned sizeMode=0;std::array<int,3> size{};
    bool divergence=false;int divergenceAmount=0;unsigned divergenceMode=0;
    bool snap=false;
    int renderDivergence=0; // extension element, distinct from legacy divergence fields
};
struct ObjectTiming {unsigned offsetCode=0,rampSamples=0;};
struct ObjectElement {
    unsigned offset=0;
    bool perObjectFlag=false;
    unsigned field5=0;
    std::vector<ObjectTiming> timing;
    std::vector<std::vector<ObjectBlock>> objects;
};
// AudioCodecs deserialize_oa_element_object 0x5fc2dc. Integer state stays
// in native Q formats; conversion into OAR coordinates is a separate stage.
inline ObjectElement ReadObjectElement(PayloadBits& bits,std::span<const SignalAssignment> signals) {
    ObjectElement out;
    switch(bits.Read(2)) {
    case 0:break;
    case 1:out.offset=Tables::Offset[bits.Read(2)];break;
    case 2:out.offset=bits.Read(5);break;
    default:throw std::runtime_error("Invalid OAM timing selector");
    }
    const unsigned blocks=bits.Read(3)+1;
    for(unsigned i=0;i<blocks;++i) {
        ObjectTiming timing;timing.offsetCode=bits.Read(6);
        switch(bits.Read(2)) {
        case 0:break;
        case 1:timing.rampSamples=512;break;
        case 2:timing.rampSamples=1536;break;
        case 3:timing.rampSamples=bits.Read(1)?Tables::RampSamples[bits.Read(4)]:bits.Read(11);break;
        }
        out.timing.push_back(timing);
    }
    out.perObjectFlag=bits.Read(1)!=0;
    if(!out.perObjectFlag)out.field5=bits.Read(5);
    for(unsigned object=0;object<signals.size();++object) {
        std::vector<ObjectBlock> decoded;
        int x=0,y=0,z=0;
        for(unsigned block=0;block<blocks;++block) {
            ObjectBlock value;value.inactive=bits.Read(1)!=0;
            const unsigned basic=value.inactive?0:block==0?1:bits.Read(2);
            unsigned mask=basic==1?3:basic==3?bits.Read(2):0;
            if(basic>=2) {
                if(decoded.empty())throw std::runtime_error("OAM update without prior block");
                value.gain=decoded.back().gain;value.priority=decoded.back().priority;
            }
            if(mask&1) {
                switch(bits.Read(2)) {
                case 0:value.gain=4096;break;
                case 1:value.gain=0;break;
                case 2:{const int code=int(bits.Read(6));const int db=std::clamp((code>=15?14:15)-code,-49,15);
                    value.gain=Tables::GainDb[db+49];break;}
                case 3:value.gain=object==0?4096:out.objects.back()[block].inactive?0:out.objects.back()[block].gain;break;
                }
            }
            if(mask&2)value.priority=bits.Read(1)?32767:Tables::Priority[bits.Read(5)];
            const unsigned spatial=value.inactive || signals[object].type!=2?0:block==0?1:bits.Read(2);
            mask=spatial==1?15:spatial==3?bits.Read(4):0;
            if(spatial>=2) {
                const auto gain=value.gain,priority=value.priority;const auto inactive=value.inactive;
                value=decoded.back();value.gain=gain;value.priority=priority;value.inactive=inactive;
            } else if(spatial==0) {x=y=31;z=0;}
            if(mask&1) {
                const bool differential=block!=0 && bits.Read(1)!=0;
                if(differential) {
                    const auto delta=[&](){const int v=int(bits.Read(3));return v<4?v:v-8;};
                    x+=delta();y+=delta();z+=delta();
                } else {
                    x=int(bits.Read(6));y=int(bits.Read(6));const bool positive=bits.Read(1)!=0;
                    z=int(bits.Read(4));if(!positive)z=-z;
                }
                if(bits.Read(1) && !bits.Read(1))bits.Read(4);
            }
            x=std::clamp(x,0,62);y=std::clamp(y,0,62);z=std::clamp(z,-15,15);
            value.position={Tables::Position6[x],Tables::Position6[y],(z<0?-1:1)*Tables::Position4[std::abs(z)]};
            if(mask&2) {value.zone=bits.Read(3);if(value.zone==7)value.zone=0;value.zoneFlag=bits.Read(1)!=0;}
            if(mask&4) {
                value.sizeMode=bits.Read(2);
                if(value.sizeMode==1)value.size[0]=Tables::Size5[bits.Read(5)];
                else if(value.sizeMode==2)for(auto& axis:value.size)axis=Tables::Size5[bits.Read(5)];
                else if(value.sizeMode==3)value.sizeMode=0;
            }
            if(mask&8) {
                value.divergence=bits.Read(1)!=0;value.divergenceAmount=0;
                if(value.divergence) {
                    const unsigned code=bits.Read(3);
                    value.divergenceAmount=code==7?32767:int((code+1)*4096);
                    value.divergenceMode=bits.Read(2);
                }
            }
            if(spatial==1 || spatial==3)value.snap=bits.Read(1)!=0;
            if(bits.Read(1)) {const unsigned bytes=bits.Read(4)+1;for(unsigned i=0;i<bytes;++i)bits.Read(8);}
            decoded.push_back(value);
        }
        out.objects.push_back(std::move(decoded));
    }
    return out;
}
inline void ReadObjectExtension(PayloadBits& bits,std::span<const SignalAssignment> signals,ObjectElement& element) {
    constexpr std::array<int,64> amounts{0,0,66,117,209,331,467,659,829,1042,1309,1643,2059,2302,2573,2872,3202,3564,3960,4391,4856,5354,5882,6437,7014,7605,8204,8803,9394,9970,10524,11051,11548,12011,12441,12835,13197,13525,13823,14092,14335,14553,14748,14924,15081,15221,15347,15459,15559,15649,15728,15799,15863,15970,16055,16123,16176,16219,16267,16301,16332,16355,16368,16384};
    constexpr std::array<unsigned,4> codes{26,29,32,63};
    if(bits.Read(1))for(unsigned object=0;object<signals.size();++object) {
        auto& blocks=element.objects.at(object);
        for(unsigned block=0;block<blocks.size();++block) {
            auto& value=blocks[block];value.renderDivergence=0;
            if(value.inactive || signals[object].type!=2)continue;
            if(!bits.Read(1))continue;
            switch(bits.Read(2)) {
            case 0:value.renderDivergence=amounts[codes[bits.Read(2)]];break;
            case 1:value.renderDivergence=block?blocks[block-1].renderDivergence:0;break;
            case 2:value.renderDivergence=amounts[bits.Read(6)];break;
            case 3:bits.Read(6);break;
            }
        }
    }
    // Second pass of deserialize_oa_element_extension (0x5FDFD4).
    // Refine the decoded Q15 position, including any earlier extension.
    // Inactive and non-object signals consume no per-block extension bits.
    if(bits.Read(1))for(unsigned object=0;object<signals.size();++object) {
        for(auto& value:element.objects.at(object)) {
            if(value.inactive || signals[object].type!=2 || !bits.Read(1))continue;
            const unsigned mask=bits.Read(3);
            if(!mask)continue;
            constexpr std::array<int,4> refinements{1,2,-1,-2};
            std::array<int,3> delta{};
            for(unsigned axis=0;axis<3;++axis)
                if(mask&(1u<<axis))delta[axis]=refinements[bits.Read(2)];
            // oamdi_get_signed_pos_codes: XY rounds away from the room
            // midpoint; Z rounds magnitude away from zero, retaining sign.
            const auto xyCode=[](int q15) {
                const int centered=q15-16384;
                const int magnitude=(std::abs(centered)*62+16384)>>15;
                return 31+(centered<0?-magnitude:magnitude);
            };
            const int zSign=value.position[2]<0?-1:1;
            const int zCode=(std::min(std::abs(value.position[2]),32767)*15+16384)>>15;
            value.position={
                Tables::ExtendedPositionXY.at(5*xyCode(value.position[0])+2+delta[0]),
                Tables::ExtendedPositionXY.at(5*xyCode(value.position[1])+2+delta[1]),
                zSign*Tables::ExtendedPositionZ.at(5*zCode+zSign*delta[2]+2)};
        }
    }
}
struct InspectedObjects {
    Header header;
    std::vector<SignalAssignment> signals;
    ObjectElement element;
    std::optional<DimensionalTrim> dimensionalTrim;
    std::optional<HeadphoneElement> headphone;
    std::optional<ObjectDescription> description;
    std::optional<BedObjectMetadata> bedMetadata;
    std::vector<unsigned> ignoredElementKinds;
};
// Parsing is not rendering: trims and headphone controls still require OAR
// application. Native skips unknown IDs and selects the first primary
// instance of each known element; alternates do not replace that instance.
inline InspectedObjects InspectObjectPayload(std::span<const std::uint8_t> payload,unsigned capacity=160) {
    PayloadBits bits(payload);InspectedObjects result;
    result.header=ReadHeader(bits,capacity);
    result.signals=ApplyAssignment(result.header.assignment,capacity);
    bool found=false;
    std::array<bool,7> present{},decoded{};
    for(unsigned i=0;i<result.header.elements;++i) {
        const auto kind=bits.Read(4),bytes=ReadElementByteCount(bits);
        const auto start=bits.Position();
        if(bytes>bits.Remaining()/8)throw std::runtime_error("Truncated OAM element");
        if(kind>=1 && kind<=6) {
            present[kind]=true;
            const unsigned alternate=result.header.alternateElements?bits.Read(4):0;
            bits.Read(1);
            if(alternate || decoded[kind])result.ignoredElementKinds.push_back(kind);
            else if(kind==1 && !found) {
                result.element=ReadObjectElement(bits,result.signals);found=true;
            } else if(kind==2 && !alternate) {
                result.dimensionalTrim=ReadDimensionalTrim(bits,unsigned(result.signals.size()));
            } else if(kind==3 && !alternate) {
                result.headphone=ReadHeadphoneElement(bits,result.signals);
            } else if(kind==4 && !alternate) {
                result.description=ReadObjectDescription(bits,unsigned(result.signals.size()),
                    found?unsigned(result.element.timing.size()):0);
            } else if(kind==5 && !alternate) {
                if(!found)throw std::runtime_error("OAM extension precedes object element");
                ReadObjectExtension(bits,result.signals,result.element);
            } else if(kind==6 && !alternate) {
                result.bedMetadata=ReadBedObjectMetadata(bits,result.header.assignment);
            }
            if(!alternate)decoded[kind]=true;
        } else result.ignoredElementKinds.push_back(kind); // Native skips reserved/unknown element IDs.
        const auto end=start+bytes*8;
        if(bits.Position()>end)throw std::runtime_error("OAM element exceeds declared length");
        while(bits.Position()<end)bits.Read(1);
    }
    if(!found)throw std::runtime_error("OAM object element absent");
    for(unsigned kind=1;kind<decoded.size();++kind)if(present[kind] && !decoded[kind])
        throw std::runtime_error("OAM alternate element has no primary instance");
    if(result.headphone && result.headphone->blocks!=result.element.timing.size())
        throw std::runtime_error("OAM headphone/object timing block mismatch");
    if(result.description && result.description->blocks!=result.element.timing.size())
        throw std::runtime_error("OAM description/object timing block mismatch");
    return result;
}
}
