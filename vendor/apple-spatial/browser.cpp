#include "audio/atmos/native_atmos_stream.hpp"
#include "audio/headphone/headphone_spatial_renderer.hpp"
#include "audio/dynamics/headphone_dynamics_pipeline.hpp"
#include <emscripten.h>

using namespace MagicAapSpatial;
namespace {
constexpr unsigned labels[]{1,2,3,4,5,6,33,34,13,15,52,54};
struct Stream {
    std::unique_ptr<AppleAtmos::NativeAtmosStream> decoder;
    AppleOar::MixInspector inspector;
    HeadphoneSpatialRenderer renderer;
    HeadphoneDynamicsPipeline48 dynamics{"/assets"};
    bool sceneEnabled=false;
    std::vector<float> output;
    std::array<std::array<float,512>,12> planes{};
    std::array<float,512> left{},right{};
    explicit Stream(bool atmos, SpatialPreset preset):
        renderer("/assets",preset,{},true,atmos ? std::span<const unsigned>(labels) : std::span<const unsigned>{}) {
        if(atmos){
            decoder=std::make_unique<AppleAtmos::NativeAtmosStream>();
            decoder->Inspect(&inspector);
        }
    }
    void render(std::span<const float> input) {
        const unsigned channels=decoder?12:2;
        for(size_t offset=0;offset<input.size()/channels;){
            const size_t n=std::min<size_t>(512,input.size()/channels-offset);
            std::array<const float*,12> ptrs{};
            for(unsigned c=0;c<channels;c++){
                for(size_t i=0;i<n;i++) planes[c][i]=input[(offset+i)*channels+c];
                ptrs[c]=planes[c].data();
            }
            if(decoder) renderer.ProcessChannels(ptrs,left.data(),right.data(),n);
            else renderer.Process(ptrs[0],ptrs[1],left.data(),right.data(),n);
            dynamics.Process(left.data(),right.data(),n);
            for(size_t i=0;i<n;i++){output.push_back(left[i]);output.push_back(right[i]);}
            offset+=n;
        }
    }
};
std::unique_ptr<Stream> stream;
std::string error;
template<class F> int run(F&& f){
    try { f(); return 0; }
    catch(const std::exception& e){error=e.what();return -1;}
}
}
extern "C" {
EMSCRIPTEN_KEEPALIVE const char* spatial_error(){return error.c_str();}
EMSCRIPTEN_KEEPALIVE int spatial_open(int atmos,int movie){
    return run([&]{stream=std::make_unique<Stream>(atmos,movie?SpatialPreset::Movie:SpatialPreset::General);});
}
EMSCRIPTEN_KEEPALIVE void spatial_close(){stream.reset();}
EMSCRIPTEN_KEEPALIVE size_t spatial_latency(){
    const auto spatial=stream->decoder?Dsp::PartitionedConvolver::block:HeadphoneSpatialRenderer::LatencyFrames();
    return spatial+stream->dynamics.LatencyFrames();
}
EMSCRIPTEN_KEEPALIVE int spatial_pose(float yaw,float pitch,float roll){
    constexpr float deg=180.f/std::numbers::pi_v<float>;
    return run([&]{stream->renderer.SetListenerRotation(ListenerRotationFromDegrees(-yaw*deg,pitch*deg,roll*deg));});
}
EMSCRIPTEN_KEEPALIVE int spatial_packet(const uint8_t* bytes,size_t size){
    return run([&]{
        stream->output.clear();
        while(size){
            if(size<6 || bytes[0]!=11 || bytes[1]!=119)throw std::runtime_error("Invalid E-AC-3 syncframe");
            size_t n=2*(1+((bytes[2]&7)<<8)+bytes[3]);
            if(n>size)throw std::runtime_error("Truncated E-AC-3 syncframe");
            stream->render(stream->decoder->Push({bytes,n}));
            bytes+=n;size-=n;
        }
    });
}
EMSCRIPTEN_KEEPALIVE int spatial_stereo(const float* pcm,size_t frames){
    return run([&]{stream->output.clear(); stream->renderer.BeginMetering(stream->sceneEnabled); stream->render({pcm,frames*2});});
}
EMSCRIPTEN_KEEPALIVE int spatial_finish(){
    return run([&]{
        stream->output.clear();
        if(stream->decoder)stream->render(stream->decoder->Drain());
        const auto n=stream->renderer.DrainFrames()+stream->dynamics.LatencyFrames();
        stream->render(std::vector<float>(n*(stream->decoder?12:2)));
    });
}
EMSCRIPTEN_KEEPALIVE const float* spatial_output(){return stream->output.data();}
EMSCRIPTEN_KEEPALIVE size_t spatial_count(){return stream->output.size();}
EMSCRIPTEN_KEEPALIVE void spatial_layers(unsigned mask){stream->renderer.SetLayers(mask);}
EMSCRIPTEN_KEEPALIVE void spatial_inspect(int active,unsigned muted){
    stream->sceneEnabled=active;
    stream->inspector.metering=active;stream->inspector.controls.muted=muted;
}
EMSCRIPTEN_KEEPALIVE int spatial_scene(float* scene){
    std::fill_n(scene,64,0.f);
    // 未使用的发声点由界面隐藏。
    std::fill_n(scene,45,std::numeric_limits<float>::quiet_NaN());
    if(!stream->decoder) {
        const auto& peaks=stream->renderer.ChannelPeaks();
        const auto& directions=stream->renderer.ChannelDirections();
        unsigned slot=0;
        for(unsigned channel=0;channel<6;channel++){
            if(channel==3){scene[45]=peaks[channel];continue;}
            const float az=directions[channel][0]*std::numbers::pi_v<float>/180;
            const float el=directions[channel][1]*std::numbers::pi_v<float>/180;
            scene[3*slot]=std::cos(el)*std::sin(az);
            scene[3*slot+1]=std::cos(el)*std::cos(az);
            scene[3*slot+2]=std::sin(el);
            scene[46+slot++]=peaks[channel];
        }
        return 1;
    }
    const auto& snapshot=stream->inspector.snapshot;
    for(unsigned i=0;i<snapshot.count;i++){
        const auto& s=snapshot.signals[i];
        const unsigned slot=stream->inspector.sceneSlots[i];
        if(slot>=16 || !s.active)continue;
        scene[45+slot]=s.peak;
        if(!slot || s.type==1)continue;
        auto p=s.position;
        if(s.type==0 && s.channel<AppleOar::kBedSpeaker.size()){
            const auto& bed=ApplePanner::NativeSpeakerPositions[AppleOar::kBedSpeaker[s.channel]];
            for(unsigned k=0;k<3;k++)p[k]=float(bed[k])/32768.f;
        }
        float* xyz=scene+3*(slot-1);
        xyz[0]=2*p[0]-1;xyz[1]=1-2*p[1];xyz[2]=p[2];
    }
    return snapshot.count!=0;
}
}
