//! Step T2 of the server's title port (`inference/ps5/README.md`, "M3, the server as a title"):
//! Vulkan in a Rust title, through the RADV archive it links (title/link.sh, which build.rs asks
//! for RADV). No loader: every command comes from RADV's `vk_icdGetInstanceProcAddr`, as
//! Magnitude's Vulkan backend will take them in a title.
//!
//! Each check says on the kernel log (klogsrv) `[magnitude-t2] ok <check>: <facts>` or `no
//! <check>: <error>`, then `done`: the device and its driver; Magnitude's Vulkan floor
//! (`seismic/backends/vulkan/src/device_info.rs`), with what it misses; a compute dispatch read
//! back and timed; how much device memory one title can hold; then Magnitude's Vulkan backend
//! itself: its discovery, a device it opens, and its probes' kernels.

#[cfg(all(target_vendor = "sie", ps5_title))]
use ps5_title_rt as _;

use ash::vk;
use std::ffi::{c_char, c_int, CStr, CString};
use std::fmt::Display;
use std::time::Instant;

extern "C" {
    fn sceKernelDebugOutText(channel: c_int, text: *const c_char) -> c_int;
    fn sceKernelUsleep(microseconds: u32) -> c_int;
    fn sceSystemServiceHideSplashScreen() -> c_int;
}

extern "system" {
    /// RADV's entry point (Mesa's driver interface), which the linked archive defines.
    fn vk_icdGetInstanceProcAddr(instance: vk::Instance, name: *const c_char) -> vk::PFN_vkVoidFunction;
}

/// The dispatch's shader (shaders/double.comp, which build.rs compiles).
const SHADER: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/double.spv"));
/// Values the dispatch doubles: 16 MiB of them.
const VALUES: u32 = 1 << 22;
/// The shader's workgroup size.
const GROUP: u32 = 256;
/// Dispatches timed after the checked one.
const TIMED: u32 = 20;
/// The allocations the memory probe makes at most, and the size of each (or the device's
/// allocation limit, where lower): 32 GiB in all, above any PS5's memory.
const PROBE_CHUNKS: usize = 64;
const PROBE_CHUNK_BYTES: u64 = 512 << 20;

/// `line` on the kernel log.
fn say(line: &str) {
    if let Ok(text) = CString::new(format!("[magnitude-t2] {line}\n")) {
        // SAFETY: a NUL-terminated line.
        unsafe { sceKernelDebugOutText(0, text.as_ptr()) };
    }
}

fn report<T: Display, E: Display>(check: &str, outcome: Result<T, E>) {
    match outcome {
        Ok(facts) => say(&format!("ok {check}: {facts}")),
        Err(error) => say(&format!("no {check}: {error}")),
    }
}

/// A Vulkan result as this program reports it: the failed command and its error.
fn vk<T>(command: &str, result: Result<T, vk::Result>) -> Result<T, String> {
    result.map_err(|error| format!("{command}: {error}"))
}

fn on(value: vk::Bool32) -> bool {
    value == vk::TRUE
}

fn text(name: Result<&CStr, std::ffi::FromBytesUntilNulError>) -> String {
    name.map_or_else(|_| "?".into(), |name| name.to_string_lossy().into_owned())
}

fn version(version: u32) -> String {
    format!("{}.{}.{}", vk::api_version_major(version), vk::api_version_minor(version), vk::api_version_patch(version))
}

fn gib(bytes: u64) -> String {
    format!("{:.2} GiB", bytes as f64 / f64::from(1u32 << 30))
}

fn main() {
    say("started");
    if let Err(error) = run() {
        say(&format!("no vulkan: {error}"));
    }
    if let Err(error) = backend() {
        say(&format!("no backend: {error}"));
    }
    say("done");
}

fn run() -> Result<(), String> {
    // SAFETY: RADV's entry point answers the global commands for a null instance, as a loader's.
    let entry = unsafe { ash::Entry::from_static_fn(ash::StaticFn { get_instance_proc_addr: vk_icdGetInstanceProcAddr }) };
    let instance_version = vk("vkEnumerateInstanceVersion", unsafe { entry.try_enumerate_instance_version() })?.unwrap_or(vk::API_VERSION_1_0);
    let application = vk::ApplicationInfo::default().application_name(c"magnitude-t2").api_version(vk::API_VERSION_1_3);
    let instance = vk("vkCreateInstance", unsafe { entry.create_instance(&vk::InstanceCreateInfo::default().application_info(&application), None) })?;
    report("instance", Ok::<_, String>(format!("Vulkan {} from RADV's entry point", version(instance_version))));
    let physicals = vk("vkEnumeratePhysicalDevices", unsafe { instance.enumerate_physical_devices() })?;
    let physical = *physicals.first().ok_or("RADV lists no physical device")?;
    let facts = describe(&instance, physical);
    let (device, queue, family) = open(&instance, physical, &facts)?;
    report("dispatch", dispatch(&device, queue, family, &facts));
    report("device memory", probe(&instance, &device, physical, &facts));
    // SAFETY: nothing of the device's is left in use.
    unsafe {
        device.destroy_device(None);
        instance.destroy_instance(None);
    }
    Ok(())
}

/// The backend's probes, the simplest kernels first: a driver's compiler may crash on one, so
/// each is named on the log before it runs.
const PROBES: [&str; 5] = ["rte_32_division", "thread_registers", "register_file", "wide_accumulators", "cooperative_matrix_f16"];

/// Magnitude's Vulkan backend on RADV: its discovery (the floor, from its own queries), a device
/// opened as its probe process opens one, and its probes, each a kernel formed by its toolchain
/// (glslang, its sealing, SPIRV-Tools), dispatched, and checked against what is expected of it.
fn backend() -> Result<(), String> {
    let descriptions = seismic_vulkan::discover().map_err(|error| error.to_string())?;
    for description in &descriptions {
        let info = &description.info;
        report(
            &format!("backend floor of {}", info.name),
            description.floor.clone().map(|()| format!("met; driver {} {}, queue family {}", info.driver_name, info.driver_info, info.queue_family)),
        );
    }
    let description = descriptions.first().ok_or("the backend discovers no device")?;
    let uuid: String = description.info.uuid.iter().map(|byte| format!("{byte:02x}")).collect();
    let opened = Instant::now();
    let device = seismic_vulkan::probe::open(&uuid)?;
    say(&format!("ok backend device: opened in {:.1} ms", opened.elapsed().as_secs_f64() * 1e3));
    for probe in PROBES {
        say(&format!("running backend probe {probe}"));
        let started = Instant::now();
        let outcome = seismic_vulkan::probe::run(&device, probe);
        report(&format!("backend probe {probe}"), outcome.map(|result| format!("{result:?} in {:.0} ms", started.elapsed().as_secs_f64() * 1e3)));
    }
    Ok(())
}

/// What the checks after `describe` need of the device.
struct Facts {
    memory: vk::PhysicalDeviceMemoryProperties,
    max_allocation: u64,
    budget: bool,
    compute_family: Option<u32>,
}

/// The device, its driver and memory on the log, and Magnitude's floor checked against it.
fn describe(instance: &ash::Instance, physical: vk::PhysicalDevice) -> Facts {
    let extensions: Vec<String> = unsafe { instance.enumerate_device_extension_properties(physical) }
        .unwrap_or_default()
        .iter()
        .map(|extension| text(extension.extension_name_as_c_str()))
        .collect();
    let has = |name: &CStr| extensions.iter().any(|extension| extension.as_bytes() == name.to_bytes());

    let mut v11 = vk::PhysicalDeviceVulkan11Properties::default();
    let mut v12 = vk::PhysicalDeviceVulkan12Properties::default();
    let mut v13 = vk::PhysicalDeviceVulkan13Properties::default();
    let base = {
        let mut properties = vk::PhysicalDeviceProperties2::default().push_next(&mut v11).push_next(&mut v12).push_next(&mut v13);
        // SAFETY: a chain of structures Vulkan 1.3 fills.
        unsafe { instance.get_physical_device_properties2(physical, &mut properties) };
        properties.properties
    };
    report(
        "device",
        Ok::<_, String>(format!(
            "{}, Vulkan {}, {} {}, {} device extensions",
            text(base.device_name_as_c_str()),
            version(base.api_version),
            text(v12.driver_name_as_c_str()),
            text(v12.driver_info_as_c_str()),
            extensions.len()
        )),
    );

    let mut f11 = vk::PhysicalDeviceVulkan11Features::default();
    let mut f12 = vk::PhysicalDeviceVulkan12Features::default();
    let mut f13 = vk::PhysicalDeviceVulkan13Features::default();
    let mut explicit = vk::PhysicalDeviceWorkgroupMemoryExplicitLayoutFeaturesKHR::default();
    let explicit_layout = has(ash::khr::workgroup_memory_explicit_layout::NAME);
    let core = {
        let mut features = vk::PhysicalDeviceFeatures2::default().push_next(&mut f11).push_next(&mut f12).push_next(&mut f13);
        if explicit_layout {
            features = features.push_next(&mut explicit);
        }
        // SAFETY: a chain of structures the device supports.
        unsafe { instance.get_physical_device_features2(physical, &mut features) };
        features.features
    };

    let memory = unsafe { instance.get_physical_device_memory_properties(physical) };
    let heaps = &memory.memory_heaps[..memory.memory_heap_count as usize];
    let types = &memory.memory_types[..memory.memory_type_count as usize];
    for (index, heap) in heaps.iter().enumerate() {
        let kinds: Vec<String> = types
            .iter()
            .enumerate()
            .filter(|(_, kind)| kind.heap_index as usize == index)
            .map(|(number, kind)| format!("{number}:{:?}", kind.property_flags))
            .collect();
        say(&format!("ok heap {index}: {} {:?}, types {}", gib(heap.size), heap.flags, kinds.join(" ")));
    }
    let budget = has(ash::ext::memory_budget::NAME);
    if budget {
        say(&format!("ok budget: {}", budgets(instance, physical, heaps.len())));
    }

    let families = unsafe { instance.get_physical_device_queue_family_properties(physical) };
    let compute_family = families.iter().position(|family| family.queue_flags.contains(vk::QueueFlags::COMPUTE)).map(|index| index as u32);
    let timed_compute = families.iter().any(|family| family.queue_flags.contains(vk::QueueFlags::COMPUTE) && family.timestamp_valid_bits > 0);
    say(&format!(
        "ok queues: {}",
        families.iter().map(|family| format!("{}x {:?}", family.queue_count, family.queue_flags)).collect::<Vec<_>>().join(", ")
    ));

    let limits = base.limits;
    let operations = vk::SubgroupFeatureFlags::BASIC
        | vk::SubgroupFeatureFlags::VOTE
        | vk::SubgroupFeatureFlags::ARITHMETIC
        | vk::SubgroupFeatureFlags::BALLOT
        | vk::SubgroupFeatureFlags::SHUFFLE
        | vk::SubgroupFeatureFlags::SHUFFLE_RELATIVE
        | vk::SubgroupFeatureFlags::CLUSTERED
        | vk::SubgroupFeatureFlags::QUAD;
    let width_32 = (v13.required_subgroup_size_stages.contains(vk::ShaderStageFlags::COMPUTE) && (v13.min_subgroup_size..=v13.max_subgroup_size).contains(&32))
        || matches!(v11.subgroup_size, 32 | 64);
    // Magnitude's floor, in device_info.rs's words (its shared-memory floor is 32 KiB there).
    let floor = [
        ("Vulkan 1.3", vk::api_version_major(base.api_version) > 1 || vk::api_version_minor(base.api_version) >= 3),
        ("a compute queue with timestamps", timed_compute),
        ("bufferDeviceAddress", on(f12.buffer_device_address)),
        ("shaderInt64", on(core.shader_int64)),
        ("shaderInt16", on(core.shader_int16)),
        ("shaderInt8", on(f12.shader_int8)),
        ("storageBuffer16BitAccess", on(f11.storage_buffer16_bit_access)),
        ("storageBuffer8BitAccess", on(f12.storage_buffer8_bit_access)),
        ("scalarBlockLayout", on(f12.scalar_block_layout)),
        ("timelineSemaphore", on(f12.timeline_semaphore)),
        ("synchronization2", on(f13.synchronization2)),
        ("maintenance4", on(f13.maintenance4)),
        ("pipelineCreationCacheControl", on(f13.pipeline_creation_cache_control)),
        ("vulkanMemoryModel", on(f12.vulkan_memory_model)),
        ("vulkanMemoryModelDeviceScope", on(f12.vulkan_memory_model_device_scope)),
        ("shaderBufferInt64Atomics", on(f12.shader_buffer_int64_atomics)),
        ("shaderSubgroupExtendedTypes", on(f12.shader_subgroup_extended_types)),
        ("shaderIntegerDotProduct", on(f13.shader_integer_dot_product)),
        ("subgroupSizeControl", on(f13.subgroup_size_control)),
        ("computeFullSubgroups", on(f13.compute_full_subgroups)),
        ("a requirable subgroup size of 32, or a fixed subgroup size of 32 or 64", width_32),
        ("subgroup operations in compute", v11.subgroup_supported_stages.contains(vk::ShaderStageFlags::COMPUTE)),
        ("the subgroup operations", v11.subgroup_supported_operations.contains(operations)),
        ("VK_KHR_workgroup_memory_explicit_layout", explicit_layout),
        (
            "workgroupMemoryExplicitLayout (base, 8-bit, 16-bit, scalar)",
            on(explicit.workgroup_memory_explicit_layout)
                && on(explicit.workgroup_memory_explicit_layout8_bit_access)
                && on(explicit.workgroup_memory_explicit_layout16_bit_access)
                && on(explicit.workgroup_memory_explicit_layout_scalar_block_layout),
        ),
        ("VK_EXT_memory_budget", budget),
        ("RTE rounding for fp32", on(v12.shader_rounding_mode_rte_float32)),
        ("SignedZeroInfNanPreserve for fp32", on(v12.shader_signed_zero_inf_nan_preserve_float32)),
        ("32 KiB of shared memory", limits.max_compute_shared_memory_size >= 32 << 10),
        ("1024 invocations per workgroup", limits.max_compute_work_group_invocations >= 1024),
        ("65535 workgroups on every axis", limits.max_compute_work_group_count.iter().all(|count| *count >= 65_535)),
        ("workgroup size (1024, 1024, 64)", limits.max_compute_work_group_size.iter().zip([1024, 1024, 64]).all(|(size, floor)| *size >= floor)),
        ("128 bytes of push constants", limits.max_push_constants_size >= 128),
        ("a device-local heap", heaps.iter().any(|heap| heap.flags.contains(vk::MemoryHeapFlags::DEVICE_LOCAL) && heap.size > 0)),
        (
            "host-visible coherent memory",
            types.iter().any(|kind| kind.property_flags.contains(vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT)),
        ),
    ];
    let missing: Vec<&str> = floor.iter().filter(|(_, met)| !met).map(|(name, _)| *name).collect();
    if missing.is_empty() {
        say(&format!("ok floor: all {} of Magnitude's Vulkan requirements met", floor.len()));
    } else {
        say(&format!("no floor: missing {}", missing.join(", ")));
    }
    // What the backend enables where the device has it.
    let optional = [
        ash::khr::cooperative_matrix::NAME,
        ash::ext::shader_atomic_float::NAME,
        c"VK_KHR_shader_fma",
        ash::khr::shader_subgroup_uniform_control_flow::NAME,
        ash::khr::shader_maximal_reconvergence::NAME,
        ash::khr::pipeline_executable_properties::NAME,
        ash::ext::memory_priority::NAME,
        c"VK_AMD_shader_core_properties",
    ];
    let (present, absent): (Vec<&CStr>, Vec<&CStr>) = optional.into_iter().partition(|name| has(name));
    let names = |list: Vec<&CStr>| list.iter().map(|name| name.to_string_lossy().into_owned()).collect::<Vec<_>>().join(" ");
    say(&format!("ok optional: has {}; lacks {}", names(present), names(absent)));
    say(&format!(
        "ok limits: subgroup {} ({}..{}), shared {} KiB, allocations up to {}, buffers up to {}, fp16 {}, int8 dot {}",
        v11.subgroup_size,
        v13.min_subgroup_size,
        v13.max_subgroup_size,
        limits.max_compute_shared_memory_size >> 10,
        gib(v11.max_memory_allocation_size),
        gib(v13.max_buffer_size),
        on(f12.shader_float16),
        on(v13.integer_dot_product8_bit_signed_accelerated),
    ));

    Facts { memory, max_allocation: v11.max_memory_allocation_size, budget, compute_family }
}

/// Each heap's budget and usage (VK_EXT_memory_budget).
fn budgets(instance: &ash::Instance, physical: vk::PhysicalDevice, heaps: usize) -> String {
    let mut budget = vk::PhysicalDeviceMemoryBudgetPropertiesEXT::default();
    {
        let mut properties = vk::PhysicalDeviceMemoryProperties2::default().push_next(&mut budget);
        // SAFETY: the device supports the extension (the caller checked).
        unsafe { instance.get_physical_device_memory_properties2(physical, &mut properties) };
    }
    (0..heaps)
        .map(|heap| format!("heap {heap} {} of {} used", gib(budget.heap_usage[heap]), gib(budget.heap_budget[heap])))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A device with one compute queue and no features beyond Vulkan 1.0's: the dispatch needs no
/// more, and a device opens before the floor's features are asked for.
fn open(instance: &ash::Instance, physical: vk::PhysicalDevice, facts: &Facts) -> Result<(ash::Device, vk::Queue, u32), String> {
    let family = facts.compute_family.ok_or("no queue family computes")?;
    let priorities = [1.0f32];
    let queues = [vk::DeviceQueueCreateInfo::default().queue_family_index(family).queue_priorities(&priorities)];
    let device = vk("vkCreateDevice", unsafe { instance.create_device(physical, &vk::DeviceCreateInfo::default().queue_create_infos(&queues), None) })?;
    // SAFETY: the family and index the device was made with.
    let queue = unsafe { device.get_device_queue(family, 0) };
    say(&format!("ok device: compute queue of family {family}"));
    Ok((device, queue, family))
}

/// The memory type for `bits` (a resource's) with `flags`, preferring device-local ones.
fn memory_type(memory: &vk::PhysicalDeviceMemoryProperties, bits: u32, flags: vk::MemoryPropertyFlags) -> Option<u32> {
    let candidates = || (0..memory.memory_type_count).filter(|index| bits & (1 << index) != 0 && memory.memory_types[*index as usize].property_flags.contains(flags));
    candidates()
        .find(|index| memory.memory_types[*index as usize].property_flags.contains(vk::MemoryPropertyFlags::DEVICE_LOCAL))
        .or_else(|| candidates().next())
}

/// VALUES values set to their index, doubled plus one by the shader, read back and checked;
/// then TIMED more dispatches timed. Objects stay unreleased where a step fails: the title
/// ends idle in any case.
fn dispatch(device: &ash::Device, queue: vk::Queue, family: u32, facts: &Facts) -> Result<String, String> {
    let bytes = u64::from(VALUES) * 4;
    let buffer = vk("vkCreateBuffer", unsafe {
        device.create_buffer(&vk::BufferCreateInfo::default().size(bytes).usage(vk::BufferUsageFlags::STORAGE_BUFFER).sharing_mode(vk::SharingMode::EXCLUSIVE), None)
    })?;
    let requirements = unsafe { device.get_buffer_memory_requirements(buffer) };
    let kind = memory_type(&facts.memory, requirements.memory_type_bits, vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT)
        .ok_or("no host-visible coherent memory for the buffer")?;
    let memory = vk("vkAllocateMemory", unsafe {
        device.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(requirements.size).memory_type_index(kind), None)
    })?;
    vk("vkBindBufferMemory", unsafe { device.bind_buffer_memory(buffer, memory, 0) })?;
    let mapped = vk("vkMapMemory", unsafe { device.map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty()) })?.cast::<u32>();
    // SAFETY: the mapping holds the buffer's VALUES values, which nothing else uses yet.
    let values = unsafe { std::slice::from_raw_parts_mut(mapped, VALUES as usize) };
    for (index, value) in values.iter_mut().enumerate() {
        *value = index as u32;
    }

    let words = ash::util::read_spv(&mut std::io::Cursor::new(SHADER)).map_err(|error| format!("the shader's SPIR-V: {error}"))?;
    let module = vk("vkCreateShaderModule", unsafe { device.create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None) })?;
    let bindings = [vk::DescriptorSetLayoutBinding::default()
        .binding(0)
        .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
        .descriptor_count(1)
        .stage_flags(vk::ShaderStageFlags::COMPUTE)];
    let set_layout = vk("vkCreateDescriptorSetLayout", unsafe { device.create_descriptor_set_layout(&vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings), None) })?;
    let set_layouts = [set_layout];
    let ranges = [vk::PushConstantRange::default().stage_flags(vk::ShaderStageFlags::COMPUTE).offset(0).size(4)];
    let layout = vk("vkCreatePipelineLayout", unsafe {
        device.create_pipeline_layout(&vk::PipelineLayoutCreateInfo::default().set_layouts(&set_layouts).push_constant_ranges(&ranges), None)
    })?;
    let stage = vk::PipelineShaderStageCreateInfo::default().stage(vk::ShaderStageFlags::COMPUTE).module(module).name(c"main");
    let built = Instant::now();
    let pipeline = unsafe { device.create_compute_pipelines(vk::PipelineCache::null(), &[vk::ComputePipelineCreateInfo::default().stage(stage).layout(layout)], None) }
        .map_err(|(_, error)| format!("vkCreateComputePipelines: {error}"))?[0];
    let compile_ms = built.elapsed().as_secs_f64() * 1e3;

    let sizes = [vk::DescriptorPoolSize::default().ty(vk::DescriptorType::STORAGE_BUFFER).descriptor_count(1)];
    let pool = vk("vkCreateDescriptorPool", unsafe { device.create_descriptor_pool(&vk::DescriptorPoolCreateInfo::default().max_sets(1).pool_sizes(&sizes), None) })?;
    let set = vk("vkAllocateDescriptorSets", unsafe {
        device.allocate_descriptor_sets(&vk::DescriptorSetAllocateInfo::default().descriptor_pool(pool).set_layouts(&set_layouts))
    })?[0];
    let buffers = [vk::DescriptorBufferInfo::default().buffer(buffer).offset(0).range(bytes)];
    let writes = [vk::WriteDescriptorSet::default().dst_set(set).dst_binding(0).descriptor_type(vk::DescriptorType::STORAGE_BUFFER).buffer_info(&buffers)];
    unsafe { device.update_descriptor_sets(&writes, &[]) };

    let commands = vk("vkCreateCommandPool", unsafe {
        device.create_command_pool(&vk::CommandPoolCreateInfo::default().queue_family_index(family).flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER), None)
    })?;
    let command = vk("vkAllocateCommandBuffers", unsafe {
        device.allocate_command_buffers(&vk::CommandBufferAllocateInfo::default().command_pool(commands).level(vk::CommandBufferLevel::PRIMARY).command_buffer_count(1))
    })?[0];
    let fence = vk("vkCreateFence", unsafe { device.create_fence(&vk::FenceCreateInfo::default(), None) })?;

    // `count` dispatches over the buffer, each after the last's writes, the host's reads after all.
    let run = |count: u32| -> Result<f64, String> {
        unsafe {
            vk("vkResetCommandBuffer", device.reset_command_buffer(command, vk::CommandBufferResetFlags::empty()))?;
            vk("vkBeginCommandBuffer", device.begin_command_buffer(command, &vk::CommandBufferBeginInfo::default().flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT)))?;
            device.cmd_bind_pipeline(command, vk::PipelineBindPoint::COMPUTE, pipeline);
            device.cmd_bind_descriptor_sets(command, vk::PipelineBindPoint::COMPUTE, layout, 0, &[set], &[]);
            device.cmd_push_constants(command, layout, vk::ShaderStageFlags::COMPUTE, 0, &VALUES.to_ne_bytes());
            for index in 0..count {
                if index > 0 {
                    let between = [vk::MemoryBarrier::default()
                        .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                        .dst_access_mask(vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE)];
                    device.cmd_pipeline_barrier(command, vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::COMPUTE_SHADER, vk::DependencyFlags::empty(), &between, &[], &[]);
                }
                device.cmd_dispatch(command, VALUES.div_ceil(GROUP), 1, 1);
            }
            let to_host = [vk::MemoryBarrier::default().src_access_mask(vk::AccessFlags::SHADER_WRITE).dst_access_mask(vk::AccessFlags::HOST_READ)];
            device.cmd_pipeline_barrier(command, vk::PipelineStageFlags::COMPUTE_SHADER, vk::PipelineStageFlags::HOST, vk::DependencyFlags::empty(), &to_host, &[], &[]);
            vk("vkEndCommandBuffer", device.end_command_buffer(command))?;
            let started = Instant::now();
            vk("vkQueueSubmit", device.queue_submit(queue, &[vk::SubmitInfo::default().command_buffers(&[command])], fence))?;
            vk("vkWaitForFences", device.wait_for_fences(&[fence], true, 10_000_000_000))?;
            let elapsed = started.elapsed().as_secs_f64();
            vk("vkResetFences", device.reset_fences(&[fence]))?;
            Ok(elapsed)
        }
    };

    let first = run(1)?;
    if let Some((index, value)) = values.iter().enumerate().find(|(index, value)| **value != (*index as u32).wrapping_mul(2).wrapping_add(1)) {
        return Err(format!("value {index} reads {value}, not {}", (index as u32).wrapping_mul(2).wrapping_add(1)));
    }
    let timed = run(TIMED)?;
    // Each dispatch reads and writes every value.
    let rate = f64::from(TIMED) * 2.0 * bytes as f64 / timed / 1e9;
    unsafe {
        device.destroy_fence(fence, None);
        device.destroy_command_pool(commands, None);
        device.destroy_descriptor_pool(pool, None);
        device.destroy_pipeline(pipeline, None);
        device.destroy_pipeline_layout(layout, None);
        device.destroy_descriptor_set_layout(set_layout, None);
        device.destroy_shader_module(module, None);
        device.unmap_memory(memory);
        device.destroy_buffer(buffer, None);
        device.free_memory(memory, None);
    }
    Ok(format!(
        "{VALUES} values right in memory type {kind}; pipeline built in {compile_ms:.1} ms, first dispatch {:.2} ms, {TIMED} more at {rate:.1} GB/s",
        first * 1e3
    ))
}

/// Device-local allocations of PROBE_CHUNK_BYTES (or the device's limit) made until one fails
/// or PROBE_CHUNKS are held, then freed: how much memory a title's GPU work can hold (step T4
/// needs Qwen's resident weights there). Nothing is formatted while they are held, as the
/// title's own heap may then be short.
fn probe(instance: &ash::Instance, device: &ash::Device, physical: vk::PhysicalDevice, facts: &Facts) -> Result<String, String> {
    let kind = memory_type(&facts.memory, u32::MAX, vk::MemoryPropertyFlags::DEVICE_LOCAL).ok_or("no device-local memory type")?;
    let chunk = PROBE_CHUNK_BYTES.min(facts.max_allocation);
    let mut held: Vec<vk::DeviceMemory> = Vec::with_capacity(PROBE_CHUNKS);
    let started = Instant::now();
    let mut failure = None;
    while held.len() < PROBE_CHUNKS {
        // SAFETY: an allocation of a type the device lists, freed below.
        match unsafe { device.allocate_memory(&vk::MemoryAllocateInfo::default().allocation_size(chunk).memory_type_index(kind), None) } {
            Ok(memory) => held.push(memory),
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    let elapsed = started.elapsed().as_secs_f64();
    let count = held.len();
    for memory in held.drain(..) {
        // SAFETY: unused allocations of this device.
        unsafe { device.free_memory(memory, None) };
    }
    let total = count as u64 * chunk;
    let budget = if facts.budget { format!("; after: {}", budgets(instance, physical, facts.memory.memory_heap_count as usize)) } else { String::new() };
    Ok(match failure {
        Some(error) => format!("{} held in type {kind} ({count} of {}) in {elapsed:.2} s, then {error}{budget}", gib(total), gib(chunk)),
        None => format!("{} held in type {kind} in {elapsed:.2} s without a refusal (the probe's cap){budget}", gib(total)),
    })
}

/// Called by the title's start code when main returns (PS5_Vulkan's `app_crt.cpp`). A title may
/// not make the exit system call, so it stays open, idle, until it is closed from the PS menu.
#[unsafe(no_mangle)]
pub extern "C" fn catchReturnFromMain(_status: c_int) -> ! {
    // SAFETY: no arguments.
    unsafe { sceSystemServiceHideSplashScreen() };
    loop {
        // SAFETY: no pointers.
        unsafe { sceKernelUsleep(60_000_000) };
    }
}
