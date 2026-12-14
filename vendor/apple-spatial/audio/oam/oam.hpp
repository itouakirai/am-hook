#pragma once
#include "../joc/joc_frame.hpp"
#include <vector>

namespace MagicAapSpatial::AppleOam {
using AppleJoc::PayloadBits;
inline constexpr unsigned kLfeAssignment=8;
inline constexpr std::array<unsigned,10> kStandardAssignments{
    0x3,0x4,0x8,0x30,0xc0,0x300,0xc00,0x3000,0xc000,0x10000};
inline unsigned ExpandAssignment(unsigned standard) {
    unsigned result=0;
    for(unsigned i=0;i<kStandardAssignments.size();++i)
        if(standard&(1u<<i))result|=kStandardAssignments[i];
    return result;
}
struct ProgramAssignment {
    unsigned dynamicObjects=0;
    bool bedFlag=false;
    std::vector<unsigned> beds;
    unsigned fieldOrder=0;
};
// AudioCodecs deserialize_program_assignment 0x5fbbc4. Parse only; the
// subsequent apply_prog_assign stage still needs its configured capacity.
inline ProgramAssignment ReadProgramAssignment(PayloadBits& bits,unsigned objects) {
    ProgramAssignment result;
    if(bits.Read(1)) {
        const bool lfe=bits.Read(1)!=0;
        if(objects<unsigned(lfe))throw std::runtime_error("Invalid OAM object count");
        result.dynamicObjects=objects-unsigned(lfe);
        if(lfe)result.beds.push_back(kLfeAssignment);
        return result;
    }
    const unsigned flags=bits.Read(4);
    if(flags==8)throw std::runtime_error("Invalid OAM program assignment");
    if(flags&1) {
        result.bedFlag=bits.Read(1)!=0;
        const unsigned count=bits.Read(1)?bits.Read(3)+2:1;
        for(unsigned i=0;i<count;++i) {
            unsigned mask;
            if(bits.Read(1))mask=kLfeAssignment;
            else if(bits.Read(1))mask=ExpandAssignment(bits.Read(10));
            else mask=bits.Read(17);
            result.beds.push_back(mask);
        }
    }
    if(flags&2) {
        result.fieldOrder=bits.Read(3)+1;
        if(result.fieldOrder>6)throw std::runtime_error("Invalid OAM field order");
    }
    if(flags&4) {
        unsigned count=bits.Read(5);
        if(count==31)count+=bits.Read(7);
        result.dynamicObjects=count+1;
    }
    if(flags&8) {
        const unsigned bytes=bits.Read(4)+1;
        for(unsigned i=0;i<bytes;++i)bits.Read(8);
    }
    return result;
}
struct Header {
    unsigned declaredObjects=0;
    ProgramAssignment assignment;
    bool alternateElements=false;
    unsigned elements=0;
    std::size_t consumedBits=0;
};
// oamdi_from_bitstream 0x5fb994 prefix. Does not claim that element payloads
// have been parsed or that program assignment has been applied/validated.
inline Header ReadHeader(PayloadBits& bits,unsigned capacity) {
    unsigned version=bits.Read(2);
    if(version==3)version+=bits.Read(3);
    if(version)throw std::runtime_error("Unsupported OAM version");
    Header header;unsigned count=bits.Read(5);
    if(count==31)count+=bits.Read(7);
    header.declaredObjects=count+1;
    if(header.declaredObjects>capacity)throw std::runtime_error("OAM capacity exceeded");
    header.assignment=ReadProgramAssignment(bits,header.declaredObjects);
    header.alternateElements=bits.Read(1)!=0;
    header.elements=bits.Read(4);
    if(header.elements==15)header.elements+=bits.Read(5);
    header.consumedBits=bits.Position();
    return header;
}
// oamdi_read_variable_bits_max 0x5fb8d0 with width=4 and maxGroups=4.
inline unsigned ReadElementByteCount(PayloadBits& bits) {
    unsigned value=0;
    for(unsigned group=0;group<4;++group) {
        value+=bits.Read(4);
        if(!bits.Read(1))return value+1;
        value=(value+1)<<4;
    }
    throw std::runtime_error("OAM element length exceeds four groups");
}
}
