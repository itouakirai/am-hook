#include "apple_asset.hpp"
#include "binary_asset_reader.hpp"
#include <fstream>
namespace MagicAapSpatial {
namespace {
using namespace AssetDetail;
class PlistReader {
public:
    explicit PlistReader(std::span<const std::uint8_t> b) : bytes(b) {
        if (b.size() < 40 || std::string(reinterpret_cast<const char*>(b.data()), 8) != "bplist00") Invalid("plist header");
        const auto t = b.size() - 32;
        offsetSize = b[t+6]; refSize = b[t+7]; count = Integer(b,t+8,8,true);
        root = Integer(b,t+16,8,true); table = Integer(b,t+24,8,true);
        if (!offsetSize || offsetSize>8 || !refSize || refSize>8 || !count || count>1000000 ||
            root>=count || table<8 || table>t || count>(t-table)/offsetSize) Invalid("plist trailer");
    }
    PlistValue Read(std::uint64_t id, unsigned depth=0) const {
        if (id>=count || depth>64) Invalid("plist reference/depth");
        auto o = Integer(bytes,table+id*offsetSize,offsetSize,true);
        if (o<8 || o>=table) Invalid("plist object offset");
        const unsigned marker=bytes[o++], kind=marker>>4;
        std::uint64_t length=marker&15;
        if ((kind==4 || kind==5 || kind==6 || kind==10 || kind==13) && length==15) {
            if (o>=table || (bytes[o]>>4)!=1 || (bytes[o]&15)>3) Invalid("plist length");
            const auto width=std::size_t(1)<<(bytes[o++]&15);
            length=Integer(bytes,o,width,true); o+=width;
        }
        PlistValue v;
        const auto ensure=[&](std::uint64_t n) { if (o>table || n>table-o) Invalid("plist payload bounds"); };
        switch(kind) {
        case 0: if (marker==9) v.number=1; else if(marker!=0 && marker!=8) Invalid("plist simple type"); break;
        case 1: {
            if (length>3) Invalid("plist integer width");
            const auto n=std::size_t(1)<<length; ensure(n);
            const auto u=Integer(bytes,o,n,true);
            v.number=n==8 ? double(std::bit_cast<std::int64_t>(u)) : double(u); break;
        }
        case 2: {
            if (length!=2 && length!=3) Invalid("plist real width");
            ensure(std::size_t(1)<<length);
            v.number=length==2 ? Float(bytes,o,true) : std::bit_cast<double>(Integer(bytes,o,8,true));
            if (!std::isfinite(v.number)) Invalid("plist real"); break;
        }
        case 4: ensure(length); v.data.assign(bytes.begin()+o,bytes.begin()+o+length); break;
        case 5: ensure(length); v.text.assign(reinterpret_cast<const char*>(bytes.data()+o),length); break;
        case 6:
            if (length>(table-o)/2) Invalid("UTF16 bounds");
            for (std::uint64_t i=0;i<length;++i) {
                const auto c=Integer(bytes,o+2*i,2,true);
                if(c<128) v.text.push_back(char(c));
                else if(c<2048) { v.text.push_back(char(0xc0|(c>>6))); v.text.push_back(char(0x80|(c&63))); }
                else { v.text.push_back(char(0xe0|(c>>12))); v.text.push_back(char(0x80|((c>>6)&63))); v.text.push_back(char(0x80|(c&63))); }
            } break;
        case 10:
            if(length>(table-o)/refSize) Invalid("array bounds");
            v.array.reserve(length);
            for(std::uint64_t i=0;i<length;++i) v.array.push_back(Read(Integer(bytes,o+i*refSize,refSize,true),depth+1));
            break;
        case 13:
            if(length>(table-o)/(2*refSize)) Invalid("dictionary bounds");
            for(std::uint64_t i=0;i<length;++i) {
                auto key=Read(Integer(bytes,o+i*refSize,refSize,true),depth+1).text;
                if(key.empty() || v.dictionary.contains(key)) Invalid("dictionary key");
                v.dictionary.emplace(std::move(key),Read(Integer(bytes,o+(length+i)*refSize,refSize,true),depth+1));
            } break;
        default: Invalid("unsupported plist type");
        }
        return v;
    }
    std::uint64_t root=0;
private:
    std::span<const std::uint8_t> bytes;
    std::uint64_t count=0,table=0;
    unsigned offsetSize=0,refSize=0;
};
}
using namespace AssetDetail;
const PlistValue& PlistValue::At(const std::string& key) const {
    auto i=dictionary.find(key); if(i==dictionary.end()) throw std::runtime_error("Missing Apple metadata key: "+key);
    return i->second;
}
double PlistValue::Number(const std::string& key,double fallback) const {
    auto i=dictionary.find(key);return i==dictionary.end()?fallback:i->second.number;
}
std::vector<std::uint8_t> ReadAsset(const std::filesystem::path& path) {
    std::ifstream f(path,std::ios::binary|std::ios::ate);
    if(!f) throw std::runtime_error("Cannot open spatial asset: "+path.string());
    const auto n=f.tellg(); if(n<=0 || n>32*1024*1024) Invalid("file length");
    std::vector<std::uint8_t> b(static_cast<std::size_t>(n));f.seekg(0);
    if(!f.read(reinterpret_cast<char*>(b.data()),n)) Invalid("truncated file");return b;
}
PlistValue ReadBinaryPlist(std::span<const std::uint8_t> bytes) {
    PlistReader p(bytes); return p.Read(p.root);
}
}
