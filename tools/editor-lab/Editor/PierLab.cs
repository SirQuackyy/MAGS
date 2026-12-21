using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Rendering.Universal;
using UnityEngine.SceneManagement;
using System.IO;

// Copied into an empty disposable test project only. Never included in AgentBridge.
public static class PierLab
{
    static Material Paint(string name, Color color)
    {
        var mat = new Material(Shader.Find("Universal Render Pipeline/Lit"));
        mat.color = color;
        AssetDatabase.CreateAsset(mat, "Assets/" + name + ".mat");
        return mat;
    }

    static GameObject Block(string name, Transform parent, Vector3 p, Vector3 size, Material mat)
    {
        var go = GameObject.CreatePrimitive(PrimitiveType.Cube);
        go.name = name;
        go.transform.SetParent(parent, false);
        go.transform.localPosition = p;
        go.transform.localScale = size;
        go.GetComponent<Renderer>().sharedMaterial = mat;
        Object.DestroyImmediate(go.GetComponent<Collider>());
        return go;
    }

    public static void Create() => CreateCore(false);

    // Dedicated geometry fixture only. Never alter the PlayMode fixture to make
    // it pass static-mesh visibility checks or remove a body from an open scene.
    public static void CreateSnap()
    {
        const string flag = ".mags-snap-geometry";
        if (Application.isBatchMode || Application.unityVersion != "6000.5.10f1" ||
            EditorApplication.isPlayingOrWillChangePlaymode || !File.Exists(flag) ||
            File.ReadAllText(flag) != "static-north-pier-v1" ||
            new DirectoryInfo(Application.dataPath).Parent?.Name != "Lab" ||
            Directory.Exists(".git") || File.Exists(".git") ||
            (File.GetAttributes("Assets") & FileAttributes.ReparsePoint) != 0 ||
            !File.Exists("Assets/Editor/PierLab.cs") || !File.Exists("Assets/PierWalk.cs"))
            throw new System.InvalidOperationException("Use a fresh, explicitly marked geometry lab.");
        foreach (var path in new[] { "Lantern.prefab", "PierRenderer.asset", "PierPipeline.asset", "Oak.mat",
            "Iron.mat", "Amber.mat", "Water.mat", "North Pier.unity", "Harbour.unity" })
            if (File.Exists("Assets/" + path) || File.Exists("Assets/" + path + ".meta"))
                throw new System.InvalidOperationException("The geometry lab must be empty.");
        CreateCore(true);
        if (SceneManager.sceneCount != 1 || SceneManager.GetActiveScene().isDirty ||
            SceneManager.GetActiveScene().path != "Assets/North Pier.unity" || GameObject.Find("Player"))
            throw new System.InvalidOperationException("Invalid geometry fixture.");
        Debug.Log("MAGS_STATIC_PIER_READY");
    }

    static void CreateCore(bool geometryOnly)
    {
        if (!File.Exists(".mags-disposable") || File.Exists("Assets/North Pier.unity") ||
            Directory.GetFiles("Assets","*.unity",SearchOption.AllDirectories).Length != 0)
            throw new System.InvalidOperationException("Empty disposable lab required");
        var data = ScriptableObject.CreateInstance<UniversalRendererData>();
        // Creating UniversalRendererData directly leaves its post resources
        // empty. A disabled renderer would make a matched-exposure comparison
        // look unchanged even when the camera and volume both opt in.
        data.postProcessData = AssetDatabase.LoadAssetAtPath<PostProcessData>(
            "Packages/com.unity.render-pipelines.universal/Runtime/Data/PostProcessData.asset");
        if (!data.postProcessData)
            throw new System.InvalidOperationException("Missing URP post-processing resources for the Pier lab.");
        AssetDatabase.CreateAsset(data,"Assets/PierRenderer.asset");
        var rp = UniversalRenderPipelineAsset.Create(data);
        AssetDatabase.CreateAsset(rp,"Assets/PierPipeline.asset");
        GraphicsSettings.defaultRenderPipeline = rp;
        QualitySettings.renderPipeline = rp;
        var scene = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Single);
        var camera = new GameObject("Main Camera", typeof(Camera), typeof(AudioListener)).GetComponent<Camera>();
        camera.gameObject.AddComponent<UniversalAdditionalCameraData>();
        camera.tag = "MainCamera";
        camera.transform.position = new Vector3(4,3,-7);
        camera.transform.LookAt(new Vector3(0,1,1));
        camera.clearFlags = CameraClearFlags.SolidColor;
        camera.backgroundColor = new Color(.42f,.64f,.84f);
        var sun = new GameObject("Evening sun").AddComponent<Light>();
        sun.gameObject.AddComponent<UniversalAdditionalLightData>();
        sun.type = LightType.Directional;
        sun.transform.rotation = Quaternion.Euler(36,-45,0);
        sun.intensity = 1.7f;
        var wood = Paint("Oak",new Color(.54f,.29f,.15f));
        var metal = Paint("Iron",new Color(.13f,.18f,.24f));
        var glow = Paint("Amber",new Color(1,.54f,.05f));
        glow.EnableKeyword("_EMISSION");
        glow.SetColor("_EmissionColor",new Color(1,.35f,.04f));
        var pier = new GameObject("Pier").transform;
        pier.localScale = new Vector3(1.25f,1,.85f);
        var lantern = Block("Pier Lantern",null,Vector3.zero,new Vector3(.7f,1,.45f),glow);
        foreach (int sign in new[]{-1,1}) {
            Block("Cap",lantern.transform,new Vector3(0,sign*.54f,0),new Vector3(1.25f,.12f,1.3f),metal);
            foreach (int x in new[]{-1,1})
                Block("Frame",lantern.transform,new Vector3(x*.47f,0,sign*.47f),new Vector3(.09f,1,.09f),metal);
        }
        var light = lantern.AddComponent<Light>();
        light.gameObject.AddComponent<UniversalAdditionalLightData>();
        light.color = new Color(1,.6f,.2f);
        light.intensity = 3;
        var prefab = PrefabUtility.SaveAsPrefabAsset(lantern, "Assets/Lantern.prefab");
        Object.DestroyImmediate(lantern);
        foreach (int sign in new[]{1,-1}) {
            var instance = (GameObject)PrefabUtility.InstantiatePrefab(prefab,pier);
            instance.name = "Pier Lantern";
            instance.transform.localPosition = new Vector3(sign*1.4f,1.6f,sign*.9f);
            PrefabUtility.RecordPrefabInstancePropertyModifications(instance);
            PrefabUtility.RecordPrefabInstancePropertyModifications(instance.transform);
            Block("Post",pier,new Vector3(sign*1.4f,.45f,sign*.9f),new Vector3(.44f,1.1f,.5f),wood);
        }
        var deck = new GameObject("Planks").transform;
        for(int i=-6;i<18;i++)
            Block("Board",deck,new Vector3(0,-.15f,i*.55f),new Vector3(4.3f,.22f,.52f),wood);
        Block("Sea",null,new Vector3(0,-.7f,0),new Vector3(120,.1f,120),Paint("Water",new Color(.07f,.34f,.5f)));
        if (!geometryOnly)
        {
            var player = GameObject.CreatePrimitive(PrimitiveType.Capsule);
            player.name = "Player";
            player.transform.position = new Vector3(0,1,-2);
            player.AddComponent<Rigidbody>().isKinematic = true;
            player.AddComponent<PierWalk>();
            player.AddComponent<AudioSource>();
        }
        var gate = new GameObject("Bell").AddComponent<BoxCollider>();
        gate.isTrigger = true;
        gate.size = new Vector3(3,4,.35f);
        gate.transform.position = Vector3.forward;
        EditorSceneManager.SaveScene(scene,"Assets/North Pier.unity");
        if (!geometryOnly)
        {
            var extra = EditorSceneManager.NewScene(NewSceneSetup.EmptyScene, NewSceneMode.Additive);
            EditorSceneManager.SaveScene(extra,"Assets/Harbour.unity");
            SceneManager.SetActiveScene(scene);
        }
        AssetDatabase.SaveAssets();
        Debug.Log("MAGS_LAB_READY");
    }
}
