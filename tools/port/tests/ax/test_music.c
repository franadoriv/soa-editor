/* File-backed integration test driver. It reads the user's file in place;
 * only ignored work/ receives the resulting PCM and diagnostic metadata. */
#include "ax.h"
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define BASE UINT32_C(0x81300000)
enum { MEM_SIZE=16384, CMD=0, SPB=1024, PB=2048, MAIN=4096, SUR=6144, OUT=8192 };
typedef struct Memory { uint8_t bytes[MEM_SIZE]; } Memory;
static uint16_t be16(const uint8_t *p) { return (uint16_t)((unsigned)p[0]*256+p[1]); }
static uint32_t be32(const uint8_t *p) { return ((uint32_t)be16(p)<<16)|be16(p+2); }
static void w16(uint8_t *p,uint16_t v) { p[0]=(uint8_t)(v>>8); p[1]=(uint8_t)v; }
static void w32(uint8_t *p,uint32_t v) { w16(p,(uint16_t)(v>>16)); w16(p+2,(uint16_t)v); }
static uint8_t *map(void *u,uint32_t a,uint32_t n) {
    Memory *m=(Memory *)u;
    if(a<BASE || a-BASE>MEM_SIZE || n>MEM_SIZE-(a-BASE)) return NULL;
    return m->bytes+(a-BASE);
}
static void c1(uint8_t **p,unsigned cmd) { w16(*p,(uint16_t)cmd); *p+=2; }
static void c3(uint8_t **p,unsigned cmd,unsigned off) { c1(p,cmd); w32(*p,BASE+off); *p+=4; }
static void c5(uint8_t **p,unsigned cmd,unsigned off,unsigned off2) { c3(p,cmd,off); w32(*p,BASE+off2); *p+=4; }
int main(int argc,char **argv) {
    FILE *input,*output;
    uint8_t header[96],*audio,*p,*cmd;
    Memory memory;
    AxHost host;
    AxState state;
    uint32_t count,payload,ratio,mode,end,first_size;
    uint64_t outputs,frames,f;
    long file_size;
    if(argc!=5) { fprintf(stderr,"usage: test_music input.dsp output.be16-stereo ratio-hex mode\n"); return 2; }
    ratio=(uint32_t)strtoul(argv[3],NULL,16); mode=(uint32_t)strtoul(argv[4],NULL,10);
    if(!ratio || ratio>0x40000 || mode>2) return 2;
    input=fopen(argv[1],"rb");
    if(!input) { perror("input"); return 2; }
    if(fseek(input,0,SEEK_END) || (file_size=ftell(input))<96 || file_size>32*1024*1024 ||
       fseek(input,0,SEEK_SET) || fread(header,1,96,input)!=96) { fclose(input); return 2; }
    count=be32(header); payload=(uint32_t)file_size-96;
    if(!count || count>50000000 || be16(header+14) || be16(header+64) || be16(header+66)) {
        fprintf(stderr,"unsupported DSP test header\n"); fclose(input); return 2;
    }
    audio=(uint8_t *)calloc((size_t)payload+256+32,1);
    if(!audio) { fclose(input); return 2; }
    if(fread(audio+256,1,payload,input)!=payload) { free(audio); fclose(input); return 2; }
    fclose(input);
    memset(&memory,0,sizeof(memory)); ax_init(&state);
    host.user=&memory; host.ram=map; host.aram=audio; host.aram_size=payload+256+32;
    p=memory.bytes+PB;
    w32(p+4,BASE+PB); w16(p+8,(uint16_t)mode); w16(p+10,1); w16(p+0x0e,1);
    /* hardware.c hwSetVolume and adsrHandle's full-scale value are 0x7fff. */
    w16(p+0x12,0x7fff); w16(p+0x64,0x7fff);
    w32(p+0x6e+4,2); /* CPU zero buffer, not visited by host on EOS */
    end=512+(count/14)*16+2+count%14;
    w32(p+0x6e+8,end); w32(p+0x6e+12,514);
    memcpy(p+0x7e,header+28,32); w16(p+0x7e+34,be16(header+62));
    w32(p+0xa6,ratio);
    cmd=memory.bytes;
    c3(&cmd,0,SPB); c3(&cmd,2,PB); c1(&cmd,3); c3(&cmd,6,MAIN);
    c3(&cmd,17,SUR); c3(&cmd,9,MAIN); c5(&cmd,14,SUR,OUT); c1(&cmd,15);
    first_size=((uint32_t)(cmd-memory.bytes)+3)&~3u;
    /* 2.0.0's inclusive one-shot end includes one extra source sample.
     * ARAM padding is explicitly allocated, never read beyond the file. */
    outputs=mode==2?(uint64_t)count+1:(((uint64_t)count+1)*65536+ratio-1)/ratio;
    frames=(outputs+159)/160;
    output=fopen(argv[2],"wb"); if(!output) { free(audio); return 2; }
    for(f=0;f<frames;++f) {
        if(ax_run(&state,&host,BASE,first_size)) {
            fprintf(stderr,"frame %llu: %s\n",(unsigned long long)f,state.message);
            fclose(output); free(audio); return 1;
        }
        if(fwrite(memory.bytes+OUT,4,160,output)!=160) { fclose(output); free(audio); return 2; }
    }
    fclose(output);
    printf("{\"source_samples\":%lu,\"sample_rate\":%lu,\"payload_bytes\":%lu,"
           "\"ratio\":%lu,\"mode\":%lu,\"frames\":%llu,\"output_samples\":%llu,"
           "\"state\":%u,\"current_address\":%lu,\"fraction\":%u,\"warnings\":%lu}\n",
           (unsigned long)count,(unsigned long)be32(header+8),(unsigned long)payload,
           (unsigned long)ratio,(unsigned long)mode,(unsigned long long)frames,
           (unsigned long long)(frames*160),be16(p+0x0e),
           (unsigned long)be32(p+0x6e+12),be16(p+0xa6+4),(unsigned long)state.warnings);
    free(audio); return 0;
}
