// ---- Studio shade inputs (shared by every Studio URP template) ----
struct ShadeInput
{
    float2 uv;          // _BaseMap-transformed UV
    float3 positionWS;
    half3 normalWS;     // normalized
    half3 viewDirWS;    // normalized, surface -> camera
    half4 baseColor;    // _BaseMap * _BaseColor
    float time;         // seconds (_Time.y)
};

ShadeInput MakeShadeInput(float2 uv, float3 positionWS, half3 normalWS)
{
    ShadeInput i;
    i.uv = uv;
    i.positionWS = positionWS;
    i.normalWS = normalize(normalWS);
    i.viewDirWS = GetWorldSpaceNormalizeViewDir(positionWS);
    i.baseColor = SAMPLE_TEXTURE2D(_BaseMap, sampler_BaseMap, uv) * _BaseColor;
    i.time = _Time.y;
    return i;
}
