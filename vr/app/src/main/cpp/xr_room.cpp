// The OpenXR side of the app. It draws nothing itself: every screen, the keyboard, the trackpad and
// the panel is a flat compositor layer with an Android Surface behind it. Decoders and canvases write
// straight into those, so a video frame reaches the display without being copied or resampled on the
// way, which gives both the lowest delay and the sharpest text.
//
// Everything runs on the thread that calls run(), including the callbacks into Java, so nothing here
// needs locking. requestExit() is the one call that may come from elsewhere.

#include <EGL/egl.h>
#include <android/log.h>
#include <jni.h>
#include <time.h>
#include <unistd.h>

#define XR_USE_PLATFORM_ANDROID
#define XR_USE_GRAPHICS_API_OPENGL_ES
#include <openxr/openxr.h>
#include <openxr/openxr_platform.h>

#include <algorithm>
#include <atomic>
#include <cstring>
#include <map>
#include <stdexcept>
#include <string>
#include <vector>

#define LOGI(...) __android_log_print(ANDROID_LOG_INFO, "vrcu-xr", __VA_ARGS__)
#define LOGW(...) __android_log_print(ANDROID_LOG_WARN, "vrcu-xr", __VA_ARGS__)

namespace {

constexpr int kHandCount = 2, kFingerCount = 5;
constexpr int kHeadFloats = 8, kTipFloats = 5;
constexpr int kFrameFloats = kHeadFloats + kHandCount * kFingerCount * kTipFloats;
constexpr int kPlacementFloats = 9;
constexpr float kPreferredRefreshHz = 120.0f;

std::atomic<bool> gExit{false};

struct Failure : std::runtime_error {
    using std::runtime_error::runtime_error;
};

struct Layer {
    XrSwapchain swapchain = XR_NULL_HANDLE;
    jobject surface = nullptr;
    int width = 0, height = 0, order = 0;
    struct Placement {
        XrPosef pose;
        XrExtent2Df size;
    };
    std::vector<Placement> placements;
};

class Room {
public:
    Room(JNIEnv* env, jobject activity, jobject callbacks) : env_(env), callbacks_(callbacks) {
        jclass type = env->GetObjectClass(callbacks);
        onStart_ = env->GetMethodID(type, "onStart", "()V");
        onShown_ = env->GetMethodID(type, "onShown", "(Z)V");
        onFrame_ = env->GetMethodID(type, "onFrame", "(J[F)V");
        createEgl();
        createInstance(activity);
        createSession();
        createSpaces();
        createHands();
        createPassthrough();
    }

    ~Room() {
        for (auto& entry : layers_) free(entry.second);
        for (XrHandTrackerEXT hand : hands_) {
            if (hand != XR_NULL_HANDLE) destroyHand_(hand);
        }
        if (passthroughLayer_ != XR_NULL_HANDLE) destroyPassthroughLayer_(passthroughLayer_);
        if (passthrough_ != XR_NULL_HANDLE) destroyPassthrough_(passthrough_);
        if (session_ != XR_NULL_HANDLE) xrDestroySession(session_);
        if (instance_ != XR_NULL_HANDLE) xrDestroyInstance(instance_);
        if (display_ != EGL_NO_DISPLAY) {
            eglMakeCurrent(display_, EGL_NO_SURFACE, EGL_NO_SURFACE, EGL_NO_CONTEXT);
            if (surface_ != EGL_NO_SURFACE) eglDestroySurface(display_, surface_);
            if (context_ != EGL_NO_CONTEXT) eglDestroyContext(display_, context_);
        }
    }

    Room(const Room&) = delete;
    Room& operator=(const Room&) = delete;

    void run() {
        env_->CallVoidMethod(callbacks_, onStart_);
        while (!finished_ && !env_->ExceptionCheck()) {
            if (gExit && !exitAsked_) {
                exitAsked_ = true;
                // Outside a running session there is nothing to wind down.
                if (!running_ || XR_FAILED(xrRequestExitSession(session_))) return;
            }
            pollEvents();
            if (running_) frame();
            else usleep(20000);
        }
    }

    jobject createLayer(int id, int width, int height) {
        destroyLayer(id);
        XrSwapchainCreateInfo info{XR_TYPE_SWAPCHAIN_CREATE_INFO};
        info.usageFlags = XR_SWAPCHAIN_USAGE_SAMPLED_BIT | XR_SWAPCHAIN_USAGE_COLOR_ATTACHMENT_BIT;
        info.width = width;
        info.height = height;
        // The extension requires the remaining fields to be zero for a Surface.
        Layer layer;
        jobject surface = nullptr;
        XrResult result = createSurfaceSwapchain_(session_, &info, &layer.swapchain, &surface);
        if (XR_FAILED(result)) {
            LOGW("no %dx%d surface for layer %d: %d", width, height, id, result);
            return nullptr;
        }
        layer.surface = env_->NewGlobalRef(surface);
        layer.width = width;
        layer.height = height;
        layers_[id] = layer;
        return surface;
    }

    void destroyLayer(int id) {
        auto found = layers_.find(id);
        if (found == layers_.end()) return;
        free(found->second);
        layers_.erase(found);
    }

    void placeLayer(int id, int order, const float* v, int count) {
        auto found = layers_.find(id);
        if (found == layers_.end()) return;
        Layer& layer = found->second;
        layer.order = order;
        layer.placements.clear();
        for (int i = 0; i < count; i++, v += kPlacementFloats) {
            layer.placements.push_back({{{v[3], v[4], v[5], v[6]}, {v[0], v[1], v[2]}}, {v[7], v[8]}});
        }
    }

    void showSurroundings(bool show) { showSurroundings_ = show; }

private:
    void check(XrResult result, const char* what) {
        if (XR_SUCCEEDED(result)) return;
        char name[XR_MAX_RESULT_STRING_SIZE] = "";
        if (instance_ != XR_NULL_HANDLE) xrResultToString(instance_, result, name);
        throw Failure(std::string(what) + ": " + (name[0] ? name : std::to_string(result)));
    }

    template <typename F>
    void load(const char* name, F& function) {
        check(xrGetInstanceProcAddr(instance_, name, reinterpret_cast<PFN_xrVoidFunction*>(&function)), name);
    }

    void free(Layer& layer) {
        env_->DeleteGlobalRef(layer.surface);
        xrDestroySwapchain(layer.swapchain);
    }

    // OpenXR wants a GL context to exist even though nothing is drawn with it.
    void createEgl() {
        display_ = eglGetDisplay(EGL_DEFAULT_DISPLAY);
        eglInitialize(display_, nullptr, nullptr);
        const EGLint configAttributes[] = {EGL_RENDERABLE_TYPE, 0x40 /* ES3 */, EGL_SURFACE_TYPE, EGL_PBUFFER_BIT,
                EGL_RED_SIZE, 8, EGL_GREEN_SIZE, 8, EGL_BLUE_SIZE, 8, EGL_ALPHA_SIZE, 8, EGL_NONE};
        EGLint count = 0;
        eglChooseConfig(display_, configAttributes, &config_, 1, &count);
        if (count == 0) throw Failure("no EGL config");
        const EGLint contextAttributes[] = {EGL_CONTEXT_CLIENT_VERSION, 3, EGL_NONE};
        context_ = eglCreateContext(display_, config_, EGL_NO_CONTEXT, contextAttributes);
        const EGLint surfaceAttributes[] = {EGL_WIDTH, 16, EGL_HEIGHT, 16, EGL_NONE};
        surface_ = eglCreatePbufferSurface(display_, config_, surfaceAttributes);
        if (context_ == EGL_NO_CONTEXT || !eglMakeCurrent(display_, surface_, surface_, context_)) {
            throw Failure("no EGL context");
        }
    }

    void createInstance(jobject activity) {
        JavaVM* vm = nullptr;
        env_->GetJavaVM(&vm);
        PFN_xrInitializeLoaderKHR initializeLoader = nullptr;
        check(xrGetInstanceProcAddr(XR_NULL_HANDLE, "xrInitializeLoaderKHR",
                reinterpret_cast<PFN_xrVoidFunction*>(&initializeLoader)), "xrInitializeLoaderKHR");
        XrLoaderInitInfoAndroidKHR loader{XR_TYPE_LOADER_INIT_INFO_ANDROID_KHR};
        loader.applicationVM = vm;
        loader.applicationContext = activity;
        check(initializeLoader(reinterpret_cast<XrLoaderInitInfoBaseHeaderKHR*>(&loader)), "loader");

        uint32_t count = 0;
        check(xrEnumerateInstanceExtensionProperties(nullptr, 0, &count, nullptr), "extensions");
        std::vector<XrExtensionProperties> offered(count, {XR_TYPE_EXTENSION_PROPERTIES});
        check(xrEnumerateInstanceExtensionProperties(nullptr, count, &count, offered.data()), "extensions");
        auto has = [&](const char* name) {
            return std::any_of(offered.begin(), offered.end(),
                    [&](const XrExtensionProperties& e) { return !strcmp(e.extensionName, name); });
        };
        std::vector<const char*> extensions = {XR_KHR_ANDROID_CREATE_INSTANCE_EXTENSION_NAME,
                XR_KHR_OPENGL_ES_ENABLE_EXTENSION_NAME, XR_KHR_ANDROID_SURFACE_SWAPCHAIN_EXTENSION_NAME};
        for (const char* name : extensions) {
            if (!has(name)) throw Failure(std::string("the headset lacks ") + name);
        }
        auto optional = [&](const char* name) {
            if (!has(name)) return false;
            extensions.push_back(name);
            return true;
        };
        handsOffered_ = optional(XR_EXT_HAND_TRACKING_EXTENSION_NAME);
        passthroughOffered_ = optional(XR_FB_PASSTHROUGH_EXTENSION_NAME);
        refreshOffered_ = optional(XR_FB_DISPLAY_REFRESH_RATE_EXTENSION_NAME);

        XrInstanceCreateInfoAndroidKHR android{XR_TYPE_INSTANCE_CREATE_INFO_ANDROID_KHR};
        android.applicationVM = vm;
        android.applicationActivity = activity;
        XrInstanceCreateInfo info{XR_TYPE_INSTANCE_CREATE_INFO, &android};
        strcpy(info.applicationInfo.applicationName, "VR Computer use");
        info.applicationInfo.apiVersion = XR_API_VERSION_1_0;
        info.enabledExtensionCount = static_cast<uint32_t>(extensions.size());
        info.enabledExtensionNames = extensions.data();
        check(xrCreateInstance(&info, &instance_), "xrCreateInstance");
        load("xrCreateSwapchainAndroidSurfaceKHR", createSurfaceSwapchain_);
    }

    void createSession() {
        XrSystemGetInfo systemInfo{XR_TYPE_SYSTEM_GET_INFO};
        systemInfo.formFactor = XR_FORM_FACTOR_HEAD_MOUNTED_DISPLAY;
        check(xrGetSystem(instance_, &systemInfo, &system_), "xrGetSystem");

        // The runtime refuses to make a session before this has been asked.
        PFN_xrGetOpenGLESGraphicsRequirementsKHR requirements = nullptr;
        load("xrGetOpenGLESGraphicsRequirementsKHR", requirements);
        XrGraphicsRequirementsOpenGLESKHR needs{XR_TYPE_GRAPHICS_REQUIREMENTS_OPENGL_ES_KHR};
        check(requirements(instance_, system_, &needs), "graphics requirements");

        XrGraphicsBindingOpenGLESAndroidKHR graphics{XR_TYPE_GRAPHICS_BINDING_OPENGL_ES_ANDROID_KHR};
        graphics.display = display_;
        graphics.config = config_;
        graphics.context = context_;
        XrSessionCreateInfo info{XR_TYPE_SESSION_CREATE_INFO, &graphics};
        info.systemId = system_;
        check(xrCreateSession(instance_, &info, &session_), "xrCreateSession");
        if (refreshOffered_) {
            load("xrEnumerateDisplayRefreshRatesFB", enumerateRefreshRates_);
            load("xrRequestDisplayRefreshRateFB", requestRefreshRate_);
        }
    }

    void createSpaces() {
        uint32_t count = 0;
        check(xrEnumerateReferenceSpaces(session_, 0, &count, nullptr), "spaces");
        std::vector<XrReferenceSpaceType> types(count);
        check(xrEnumerateReferenceSpaces(session_, count, &count, types.data()), "spaces");
        bool stage = std::find(types.begin(), types.end(), XR_REFERENCE_SPACE_TYPE_STAGE) != types.end();
        XrReferenceSpaceCreateInfo info{XR_TYPE_REFERENCE_SPACE_CREATE_INFO};
        info.poseInReferenceSpace.orientation.w = 1;
        // The stage is tied to the room, so the keyboard stays on the table when the view is recentred.
        info.referenceSpaceType = stage ? XR_REFERENCE_SPACE_TYPE_STAGE : XR_REFERENCE_SPACE_TYPE_LOCAL;
        check(xrCreateReferenceSpace(session_, &info, &room_), "room space");
        info.referenceSpaceType = XR_REFERENCE_SPACE_TYPE_VIEW;
        check(xrCreateReferenceSpace(session_, &info, &view_), "view space");
    }

    void createHands() {
        if (!handsOffered_) return;
        XrSystemHandTrackingPropertiesEXT support{XR_TYPE_SYSTEM_HAND_TRACKING_PROPERTIES_EXT};
        XrSystemProperties properties{XR_TYPE_SYSTEM_PROPERTIES, &support};
        if (XR_FAILED(xrGetSystemProperties(instance_, system_, &properties)) || !support.supportsHandTracking) {
            LOGW("hand tracking is not available");
            return;
        }
        PFN_xrCreateHandTrackerEXT create = nullptr;
        load("xrCreateHandTrackerEXT", create);
        load("xrDestroyHandTrackerEXT", destroyHand_);
        load("xrLocateHandJointsEXT", locateJoints_);
        for (int i = 0; i < kHandCount; i++) {
            XrHandTrackerCreateInfoEXT info{XR_TYPE_HAND_TRACKER_CREATE_INFO_EXT};
            info.hand = i == 0 ? XR_HAND_LEFT_EXT : XR_HAND_RIGHT_EXT;
            info.handJointSet = XR_HAND_JOINT_SET_DEFAULT_EXT;
            XrResult result = create(session_, &info, &hands_[i]);
            if (XR_FAILED(result)) {
                LOGW("no tracker for hand %d: %d", i, result);
                hands_[i] = XR_NULL_HANDLE;
            }
        }
    }

    // Shows the real room, which is what lets the user see the table, their hands and a real keyboard.
    void createPassthrough() {
        if (!passthroughOffered_) return;
        PFN_xrCreatePassthroughFB create = nullptr;
        PFN_xrCreatePassthroughLayerFB createLayer = nullptr;
        load("xrCreatePassthroughFB", create);
        load("xrDestroyPassthroughFB", destroyPassthrough_);
        load("xrCreatePassthroughLayerFB", createLayer);
        load("xrDestroyPassthroughLayerFB", destroyPassthroughLayer_);
        XrPassthroughCreateInfoFB info{XR_TYPE_PASSTHROUGH_CREATE_INFO_FB};
        info.flags = XR_PASSTHROUGH_IS_RUNNING_AT_CREATION_BIT_FB;
        XrResult result = create(session_, &info, &passthrough_);
        if (XR_SUCCEEDED(result)) {
            XrPassthroughLayerCreateInfoFB layer{XR_TYPE_PASSTHROUGH_LAYER_CREATE_INFO_FB};
            layer.passthrough = passthrough_;
            layer.flags = XR_PASSTHROUGH_IS_RUNNING_AT_CREATION_BIT_FB;
            layer.purpose = XR_PASSTHROUGH_LAYER_PURPOSE_RECONSTRUCTION_FB;
            result = createLayer(session_, &layer, &passthroughLayer_);
        }
        if (XR_FAILED(result)) {
            LOGW("the room cannot be shown: %d", result);
            passthroughLayer_ = XR_NULL_HANDLE;
        }
    }

    void raiseRefreshRate() {
        if (!refreshOffered_) return;
        uint32_t count = 0;
        if (XR_FAILED(enumerateRefreshRates_(session_, 0, &count, nullptr)) || count == 0) return;
        std::vector<float> rates(count);
        if (XR_FAILED(enumerateRefreshRates_(session_, count, &count, rates.data()))) return;
        float best = 0;
        for (float rate : rates) {
            if (rate <= kPreferredRefreshHz + 0.5f) best = std::max(best, rate);
        }
        if (best > 0) LOGI("refresh rate %.0f: %d", best, requestRefreshRate_(session_, best));
    }

    void pollEvents() {
        XrEventDataBuffer event{XR_TYPE_EVENT_DATA_BUFFER};
        while (xrPollEvent(instance_, &event) == XR_SUCCESS) {
            if (event.type == XR_TYPE_EVENT_DATA_INSTANCE_LOSS_PENDING) {
                finished_ = true;
            } else if (event.type == XR_TYPE_EVENT_DATA_SESSION_STATE_CHANGED) {
                changeState(reinterpret_cast<XrEventDataSessionStateChanged*>(&event)->state);
            }
            event = {XR_TYPE_EVENT_DATA_BUFFER};
        }
    }

    void changeState(XrSessionState state) {
        LOGI("session state %d", state);
        switch (state) {
            case XR_SESSION_STATE_READY: {
                XrSessionBeginInfo info{XR_TYPE_SESSION_BEGIN_INFO};
                info.primaryViewConfigurationType = XR_VIEW_CONFIGURATION_TYPE_PRIMARY_STEREO;
                check(xrBeginSession(session_, &info), "xrBeginSession");
                running_ = true;
                raiseRefreshRate();
                env_->CallVoidMethod(callbacks_, onShown_, JNI_TRUE);
                break;
            }
            case XR_SESSION_STATE_STOPPING:
                running_ = false;
                xrEndSession(session_);
                env_->CallVoidMethod(callbacks_, onShown_, JNI_FALSE);
                break;
            case XR_SESSION_STATE_EXITING:
            case XR_SESSION_STATE_LOSS_PENDING:
                finished_ = true;
                break;
            default:
                break;
        }
    }

    void frame() {
        XrFrameState state{XR_TYPE_FRAME_STATE};
        check(xrWaitFrame(session_, nullptr, &state), "xrWaitFrame");
        check(xrBeginFrame(session_, nullptr), "xrBeginFrame");
        reportFrame(state.predictedDisplayTime);

        std::vector<const XrCompositionLayerBaseHeader*> shown;
        XrCompositionLayerPassthroughFB surroundings{XR_TYPE_COMPOSITION_LAYER_PASSTHROUGH_FB};
        std::vector<XrCompositionLayerQuad> quads;
        if (state.shouldRender) {
            if (showSurroundings_ && passthroughLayer_ != XR_NULL_HANDLE) {
                surroundings.flags = XR_COMPOSITION_LAYER_BLEND_TEXTURE_SOURCE_ALPHA_BIT;
                surroundings.layerHandle = passthroughLayer_;
                shown.push_back(reinterpret_cast<XrCompositionLayerBaseHeader*>(&surroundings));
            }
            quads = buildQuads();
            for (const XrCompositionLayerQuad& quad : quads) {
                shown.push_back(reinterpret_cast<const XrCompositionLayerBaseHeader*>(&quad));
            }
        }
        XrFrameEndInfo end{XR_TYPE_FRAME_END_INFO};
        end.displayTime = state.predictedDisplayTime;
        end.environmentBlendMode = XR_ENVIRONMENT_BLEND_MODE_OPAQUE;
        end.layerCount = static_cast<uint32_t>(shown.size());
        end.layers = shown.data();
        XrResult result = xrEndFrame(session_, &end);
        if (XR_FAILED(result) && result != lastEndResult_) LOGW("xrEndFrame: %d", result);
        lastEndResult_ = result;
    }

    std::vector<XrCompositionLayerQuad> buildQuads() {
        std::vector<const Layer*> sorted;
        for (const auto& entry : layers_) sorted.push_back(&entry.second);
        std::stable_sort(sorted.begin(), sorted.end(),
                [](const Layer* a, const Layer* b) { return a->order < b->order; });
        std::vector<XrCompositionLayerQuad> quads;
        for (const Layer* layer : sorted) {
            for (const Layer::Placement& place : layer->placements) {
                XrCompositionLayerQuad quad{XR_TYPE_COMPOSITION_LAYER_QUAD};
                // Android canvases store colours already multiplied by alpha, which is the default here.
                quad.layerFlags = XR_COMPOSITION_LAYER_BLEND_TEXTURE_SOURCE_ALPHA_BIT;
                quad.space = room_;
                quad.eyeVisibility = XR_EYE_VISIBILITY_BOTH;
                quad.subImage.swapchain = layer->swapchain;
                quad.subImage.imageRect.extent = {layer->width, layer->height};
                quad.pose = place.pose;
                quad.size = place.size;
                quads.push_back(quad);
            }
        }
        return quads;
    }

    void reportFrame(XrTime time) {
        float data[kFrameFloats] = {};
        XrSpaceLocation head{XR_TYPE_SPACE_LOCATION};
        constexpr XrSpaceLocationFlags located =
                XR_SPACE_LOCATION_POSITION_VALID_BIT | XR_SPACE_LOCATION_ORIENTATION_VALID_BIT;
        if (XR_SUCCEEDED(xrLocateSpace(view_, room_, time, &head)) && (head.locationFlags & located) == located) {
            const XrPosef& p = head.pose;
            const float values[kHeadFloats] = {p.position.x, p.position.y, p.position.z,
                    p.orientation.x, p.orientation.y, p.orientation.z, p.orientation.w, 1};
            memcpy(data, values, sizeof(values));
        }
        for (int h = 0; h < kHandCount; h++) {
            if (hands_[h] != XR_NULL_HANDLE) locateTips(h, time, data + kHeadFloats + h * kFingerCount * kTipFloats);
        }
        timespec now{};
        clock_gettime(CLOCK_MONOTONIC, &now);
        jfloatArray array = env_->NewFloatArray(kFrameFloats);
        env_->SetFloatArrayRegion(array, 0, kFrameFloats, data);
        env_->CallVoidMethod(callbacks_, onFrame_,
                static_cast<jlong>(now.tv_sec) * 1000000000 + now.tv_nsec, array);
        env_->DeleteLocalRef(array);
    }

    void locateTips(int hand, XrTime time, float* out) {
        static constexpr XrHandJointEXT tips[kFingerCount] = {XR_HAND_JOINT_THUMB_TIP_EXT,
                XR_HAND_JOINT_INDEX_TIP_EXT, XR_HAND_JOINT_MIDDLE_TIP_EXT, XR_HAND_JOINT_RING_TIP_EXT,
                XR_HAND_JOINT_LITTLE_TIP_EXT};
        XrHandJointLocationEXT joints[XR_HAND_JOINT_COUNT_EXT];
        XrHandJointLocationsEXT locations{XR_TYPE_HAND_JOINT_LOCATIONS_EXT};
        locations.jointCount = XR_HAND_JOINT_COUNT_EXT;
        locations.jointLocations = joints;
        XrHandJointsLocateInfoEXT info{XR_TYPE_HAND_JOINTS_LOCATE_INFO_EXT};
        info.baseSpace = room_;
        info.time = time;
        if (XR_FAILED(locateJoints_(hands_[hand], &info, &locations)) || !locations.isActive) return;
        for (int f = 0; f < kFingerCount; f++, out += kTipFloats) {
            const XrHandJointLocationEXT& joint = joints[tips[f]];
            if (!(joint.locationFlags & XR_SPACE_LOCATION_POSITION_VALID_BIT)) continue;
            out[0] = joint.pose.position.x;
            out[1] = joint.pose.position.y;
            out[2] = joint.pose.position.z;
            out[3] = joint.radius;
            out[4] = 1;
        }
    }

    JNIEnv* env_;
    jobject callbacks_;
    jmethodID onStart_ = nullptr, onShown_ = nullptr, onFrame_ = nullptr;

    EGLDisplay display_ = EGL_NO_DISPLAY;
    EGLConfig config_ = nullptr;
    EGLContext context_ = EGL_NO_CONTEXT;
    EGLSurface surface_ = EGL_NO_SURFACE;

    XrInstance instance_ = XR_NULL_HANDLE;
    XrSystemId system_ = XR_NULL_SYSTEM_ID;
    XrSession session_ = XR_NULL_HANDLE;
    XrSpace room_ = XR_NULL_HANDLE, view_ = XR_NULL_HANDLE;
    XrHandTrackerEXT hands_[kHandCount] = {};
    XrPassthroughFB passthrough_ = XR_NULL_HANDLE;
    XrPassthroughLayerFB passthroughLayer_ = XR_NULL_HANDLE;

    bool handsOffered_ = false, passthroughOffered_ = false, refreshOffered_ = false;
    bool running_ = false, finished_ = false, exitAsked_ = false, showSurroundings_ = true;
    XrResult lastEndResult_ = XR_SUCCESS;
    std::map<int, Layer> layers_;

    PFN_xrCreateSwapchainAndroidSurfaceKHR createSurfaceSwapchain_ = nullptr;
    PFN_xrDestroyHandTrackerEXT destroyHand_ = nullptr;
    PFN_xrLocateHandJointsEXT locateJoints_ = nullptr;
    PFN_xrDestroyPassthroughFB destroyPassthrough_ = nullptr;
    PFN_xrDestroyPassthroughLayerFB destroyPassthroughLayer_ = nullptr;
    PFN_xrEnumerateDisplayRefreshRatesFB enumerateRefreshRates_ = nullptr;
    PFN_xrRequestDisplayRefreshRateFB requestRefreshRate_ = nullptr;
};

Room* gRoom = nullptr;

}  // namespace

#define NATIVE(type, name) extern "C" JNIEXPORT type JNICALL Java_se_vrcu_vr_NativeRoom_##name

NATIVE(jstring, run)(JNIEnv* env, jclass, jobject activity, jobject callbacks) {
    gExit = false;
    std::string failure;
    try {
        Room room(env, activity, callbacks);
        gRoom = &room;
        room.run();
        gRoom = nullptr;
    } catch (const Failure& e) {
        gRoom = nullptr;
        failure = e.what();
        LOGW("%s", failure.c_str());
    }
    if (env->ExceptionCheck() || failure.empty()) return nullptr;
    return env->NewStringUTF(failure.c_str());
}

NATIVE(void, requestExit)(JNIEnv*, jclass) { gExit = true; }

NATIVE(jobject, createLayer)(JNIEnv*, jclass, jint id, jint width, jint height) {
    return gRoom->createLayer(id, width, height);
}

NATIVE(void, destroyLayer)(JNIEnv*, jclass, jint id) { gRoom->destroyLayer(id); }

NATIVE(void, placeLayer)(JNIEnv* env, jclass, jint id, jint order, jfloatArray placements, jint count) {
    std::vector<float> values(static_cast<size_t>(count) * kPlacementFloats);
    env->GetFloatArrayRegion(placements, 0, static_cast<jsize>(values.size()), values.data());
    if (!env->ExceptionCheck()) gRoom->placeLayer(id, order, values.data(), count);
}

NATIVE(void, showSurroundings)(JNIEnv*, jclass, jboolean show) { gRoom->showSurroundings(show); }
