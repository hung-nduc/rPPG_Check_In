package rppg.checkin.ui

enum class Processor(val label: String) { NPU("NPU"), GPU("GPU"), CPU("CPU") }

enum class DetectorModel(val label: String) {
    QUALCOMM_FLOAT("Qualcomm float"),
    QUALCOMM_8BIT("Qualcomm 8-bit"),
    MEDIAPIPE("MediaPipe"),
}

/**
 * The Setup screen's two choices (processor and model) and the detector value of the config
 * (`gpu`, `cpu`, `qnn-gpu`, `qnn-cpu`, `npu`, `npu-w8a8`) they stand for. Not every pair exists:
 * the 8-bit model only runs on the NPU, and MediaPipe only on the GPU or CPU.
 */
data class DetectorChoice(val processor: Processor, val model: DetectorModel) {
    /** The detector value of this pair; the pair must be [valid]. */
    val detector: String
        get() = when (processor to model) {
            Processor.NPU to DetectorModel.QUALCOMM_FLOAT -> "npu"
            Processor.NPU to DetectorModel.QUALCOMM_8BIT -> "npu-w8a8"
            Processor.GPU to DetectorModel.QUALCOMM_FLOAT -> "qnn-gpu"
            Processor.GPU to DetectorModel.MEDIAPIPE -> "gpu"
            Processor.CPU to DetectorModel.QUALCOMM_FLOAT -> "qnn-cpu"
            else -> "cpu" // CPU + MediaPipe
        }

    val valid: Boolean get() = isValid(processor, model)

    /** Another processor; if the model does not exist there, the nearest one that does (Qualcomm float). */
    fun withProcessor(p: Processor): DetectorChoice =
        if (isValid(p, model)) copy(processor = p) else DetectorChoice(p, DetectorModel.QUALCOMM_FLOAT)

    /** Another model on the same processor; unchanged if that pair does not exist. */
    fun withModel(m: DetectorModel): DetectorChoice = if (isValid(processor, m)) copy(model = m) else this

    companion object {
        fun isValid(p: Processor, m: DetectorModel): Boolean = when (m) {
            DetectorModel.QUALCOMM_FLOAT -> true
            DetectorModel.QUALCOMM_8BIT -> p == Processor.NPU
            DetectorModel.MEDIAPIPE -> p != Processor.NPU
        }

        /** The pair for a detector value; unknown values read as MediaPipe on the GPU (the default). */
        fun parse(detector: String): DetectorChoice = when (detector) {
            "npu" -> DetectorChoice(Processor.NPU, DetectorModel.QUALCOMM_FLOAT)
            "npu-w8a8" -> DetectorChoice(Processor.NPU, DetectorModel.QUALCOMM_8BIT)
            "qnn-gpu" -> DetectorChoice(Processor.GPU, DetectorModel.QUALCOMM_FLOAT)
            "qnn-cpu" -> DetectorChoice(Processor.CPU, DetectorModel.QUALCOMM_FLOAT)
            "cpu" -> DetectorChoice(Processor.CPU, DetectorModel.MEDIAPIPE)
            else -> DetectorChoice(Processor.GPU, DetectorModel.MEDIAPIPE)
        }
    }
}
