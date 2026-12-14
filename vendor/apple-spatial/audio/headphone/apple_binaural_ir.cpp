#include "apple_binaural_ir.hpp"
#include "../assets_io/binary_asset_reader.hpp"
#include "apple_directional_delay.hpp"
#include <algorithm>
#include <bit>
#include <cmath>
#include <fstream>
#include <limits>
#include <numbers>
#include <stdexcept>

namespace MagicAapSpatial {
namespace {
using namespace AssetDetail;
float Wrap(float a) { a=std::fmod(a,360.f); return a<0?a+360:a; }
std::vector<float> HrtfDelay(std::span<const float> input,float delay) {
    return BakeAppleDirectionalDelay(input,delay);
}
}
AppleBinauralIrDataset::AppleBinauralIrDataset(const std::filesystem::path& file) {
    const auto b=ReadAsset(file);const auto n=Integer(b,0,4,false);
    if(n>b.size()-4) Invalid("IR plist length");
    const auto d=ReadBinaryPlist(std::span(b).subspan(4,n));
    if(d.At("SampleRate").number!=48000 || d.At("NumChannels").number!=2) Invalid("only 48 kHz binaural IRs are supported");
    const auto len=d.At("FilterLength").number, num=d.At("TotalNumCoordinates").number;
    if(len<1 || len>65536 || len!=std::floor(len) || num<1 || num>10000 || num!=std::floor(num)) Invalid("IR dimensions");
    length_=std::size_t(len); const auto count=std::size_t(num);
    const auto& dims=d.At("Dimensions").array;
    if(dims.empty() || dims.size()>9) Invalid("IR axes");
    int az=-1,el=-1;
    for(std::size_t i=0;i<dims.size();++i) {
        const auto& name=dims[i].At("Name").text;
        const auto interpolation=dims[i].Number("Interpolation",0);
        if(interpolation!=0 && interpolation!=1) Invalid("unsupported interpolation enum");
        if(name=="Azimuth") {az=int(i); azimuthLinear_=interpolation==1;}
        else if(name=="Elevation") {el=int(i); elevationLinear_=interpolation==1;}
        else Invalid("unsupported IR axis");
    }
    const auto& format=d.At("CoefficientFormat").text;
    if(format!="int16" && format!="float32") Invalid("coefficient format");
    const std::size_t width=format=="int16"?2:4;
    auto di=d.dictionary.find("DelayFormat");
    const bool delays=di!=d.dictionary.end();
    if(delays && di->second.text!="float32") Invalid("delay format");
    const auto u=d.dictionary.find("UserData");
    const double modelingDelay=u==d.dictionary.end()?0:u->second.Number("ModelingDelay",0);
    if(!std::isfinite(modelingDelay)||modelingDelay<0||modelingDelay>65536||modelingDelay!=std::floor(modelingDelay))
        Invalid("modeling delay");
    modelingDelay_=std::size_t(modelingDelay);
    bakedDelay_=u!=d.dictionary.end() && u->second.Number("DelayBakedInCoeffs",0)!=0;
    float scale=float(d.Number("FilterScaleFactor",1));
    // libAudioDSPCore ARM64 0x2B137D9D4-0x2B137D9F8: normalize
    // decoded coefficients by metadata RMS before building FFT kernels.
    // The supplied HRIRs specify 1.412538; room IRs omit the field.
    const float rms=u==d.dictionary.end()?1.f:float(u->second.Number("DiffuseFieldPowerRMS",1));
    if(!std::isfinite(rms))Invalid("nonfinite diffuse-field RMS");
    if(std::abs(rms)>0x1p-23f)scale/=rms;
    const auto recordSize=4*dims.size()+2*(length_*width+(delays?4:0));
    if(count*recordSize!=b.size()-4-n) Invalid("IR payload length mismatch");
    auto offset=4+n; records_.reserve(count);
    for(std::size_t i=0;i<count;++i) {
        Record r;
        if(az>=0) r.azimuth=Wrap(Float(b,offset+az*4));
        if(el>=0) r.elevation=Float(b,offset+el*4);
        offset+=4*dims.size();
        for(int ear=0;ear<2;++ear) {
            r.coefficients[ear].resize(length_);
            for(std::size_t j=0;j<length_;++j,offset+=width)
                r.coefficients[ear][j]=scale*(width==2 ? float(std::bit_cast<std::int16_t>(std::uint16_t(Integer(b,offset,2,false)))) : Float(b,offset));
            if(delays) {r.delays[ear]=Float(b,offset);offset+=4;}
            if(r.delays[ear]<0 || r.delays[ear]>4800.f) Invalid("sample delay outside supported range");
        }
        records_.push_back(std::move(r));
    }
    const auto triangulation=d.dictionary.find("TriangulationData");
    if(triangulation!=d.dictionary.end()) {
        const auto& td=triangulation->second;
        const auto& meshes=td.At("TriVertices").array;
        const auto& assignments=td.At("TriAssignment").data;
        if(td.At("NumTriangulations").number!=1 || meshes.size()!=1 || assignments.size()!=4*count ||
           az<0 || el<0 || !azimuthLinear_ || !elevationLinear_) Invalid("unsupported triangulation layout");
        for(std::size_t i=0;i<count;++i) if(Integer(assignments,4*i,4,true)!=0) Invalid("triangulation assignment");
        const auto& mesh=meshes[0].data;
        if(mesh.empty() || mesh.size()%12 || mesh.size()/12!=2*count-4) Invalid("triangulation dimensions");
        const auto cross=[](const auto& a,const auto& b) {return std::array<double,3>{a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]};};
        for(std::size_t i=0;i<mesh.size();i+=12) {
            Triangle t;std::array<std::array<double,3>,3> v;
            for(int j=0;j<3;++j) {
                t.vertices[j]=std::size_t(Integer(mesh,i+4*j,4,true));
                if(t.vertices[j]>=count) Invalid("triangle vertex index");
                const auto& r=records_[t.vertices[j]];
                const double a=r.azimuth*std::numbers::pi/180.,e=r.elevation*std::numbers::pi/180.;
                // Apple stores Cartesian vertices as float before double inversion.
                v[j]={float(std::cos(a)*std::cos(e)),float(std::sin(a)*std::cos(e)),float(std::sin(e))};
            }
            t.inverse={cross(v[1],v[2]),cross(v[2],v[0]),cross(v[0],v[1])};
            double determinant=0;for(int j=0;j<3;++j)determinant+=v[0][j]*t.inverse[0][j];
            if(std::abs(determinant)<1e-12) Invalid("degenerate triangle");
            for(auto& row:t.inverse)for(auto& x:row)x/=determinant;
            triangles_.push_back(t);
        }
    }
}
std::vector<float> AppleBinauralIrDataset::InternalizedFilter() const {
    // 0x5CDF4 initializes +696 to the IR processor latency. At radius zero,
    // 0x3EE260 mixes that delayed input instead of the directional HRIR, then
    // passes it through +360 with directional delay scaled by (1-v106)=0.
    std::vector<float> impulse(modelingDelay_+1);
    impulse.back()=1.f;
    return HrtfDelay(impulse,0.f);
}
std::array<std::vector<float>,2> AppleBinauralIrDataset::Evaluate(float azimuth,float elevation,bool hrtfDelay) const {
    auto evaluated=EvaluateSeparate(azimuth,elevation);
    if(hrtfDelay)for(int ear=0;ear<2;++ear)
        evaluated.coefficients[ear]=HrtfDelay(evaluated.coefficients[ear],evaluated.delays[ear]);
    return std::move(evaluated.coefficients);
}
AppleBinauralIrDataset::Evaluation AppleBinauralIrDataset::EvaluateSeparate(float azimuth,float elevation) const {
    if(!std::isfinite(azimuth)||!std::isfinite(elevation)) Invalid("query direction");
    const float az=Wrap(azimuth);
    std::array<const Record*,4> chosen{};std::array<float,4> weights{};
    if(!triangles_.empty()) {
        // libAudioDSPCore triangleLookup / getTriangleIndicesAndCoordinates:
        // inverse basis times unit direction, containment epsilon, L1 weights.
        // Exhaustive search replaces Apple's acceleration bins during preparation.
        const double a=az*std::numbers::pi/180.,e=elevation*std::numbers::pi/180.;
        const std::array<float,3> direction={float(std::cos(a)*std::cos(e)),float(std::sin(a)*std::cos(e)),float(std::sin(e))};
        bool found=false;
        for(const auto& t:triangles_) {
            std::array<double,3> w{};
            for(int j=0;j<3;++j)for(int k=0;k<3;++k)w[j]+=t.inverse[j][k]*direction[k];
            if(w[0]<=-0x1p-23 || w[1]<=-0x1p-23 || w[2]<=-0x1p-23)continue;
            float total=0;for(int j=0;j<3;++j){weights[j]=float(w[j]);total+=std::abs(weights[j]);}
            if(total==0)Invalid("zero triangle weights");
            for(int j=0;j<3;++j){chosen[j]=&records_[t.vertices[j]];weights[j]/=total;}
            chosen[3]=chosen[0];found=true;break;
        }
        if(!found)Invalid("direction outside triangulation");
    } else {
    // Non-triangulated room assets use their recorded nearest-neighbor mode.
    float lo=-1000,hi=1000;
    for(const auto& r:records_) {if(r.elevation<=elevation) lo=std::max(lo,r.elevation);if(r.elevation>=elevation) hi=std::min(hi,r.elevation);}
    if(lo==-1000) lo=hi;if(hi==1000) hi=lo;
    if(!elevationLinear_) lo=hi=(elevation-lo<=hi-elevation?lo:hi);
    const float t=hi==lo?0:(elevation-lo)/(hi-lo);
    for(int ring=0;ring<2;++ring) {
        const float e=ring?hi:lo;float below=361,above=361;
        const Record *l=nullptr,*r=nullptr;
        for(const auto& rec:records_) if(rec.elevation==e) {
            const float dl=Wrap(az-rec.azimuth),dr=Wrap(rec.azimuth-az);
            if(dl<below){below=dl;l=&rec;}if(dr<above){above=dr;r=&rec;}
        }
        if(!l||!r) Invalid("empty coordinate ring");
        if(!azimuthLinear_) {l=r=below<=above?l:r;below=above=0;}
        const float a=below+above==0?0:below/(below+above), rw=ring?t:1-t;
        chosen[ring*2]=l;chosen[ring*2+1]=r;weights[ring*2]=rw*(1-a);weights[ring*2+1]=rw*a;
    }
    }
    Evaluation result;
    for(int ear=0;ear<2;++ear) {
        float delay=0;
        for(int i=0;i<4;++i) delay+=weights[i]*chosen[i]->delays[ear];
        result.coefficients[ear].resize(length_);
        for(std::size_t j=0;j<length_;++j) {
            float value=0;for(int i=0;i<4;++i) value+=weights[i]*chosen[i]->coefficients[ear][j];
            result.coefficients[ear][j]=value;
        }
        result.delays[ear]=bakedDelay_?0:std::max(0.f,delay);
    }
    return result;
}
}
