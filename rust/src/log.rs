//! Messages on standard error in the format of the Java program.

fn emit(level: &str, component: &str, message: &str) {
    eprintln!("[{level}] [{component}]: {message}");
}

pub fn info(component: &str, message: &str) {
    emit("INFO", component, message);
}

pub fn warning(component: &str, message: &str) {
    emit("WARNING", component, message);
}

pub fn error(component: &str, message: &str) {
    emit("ERROR", component, message);
}
