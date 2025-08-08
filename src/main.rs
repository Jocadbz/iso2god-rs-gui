use gtk::gio::prelude::*;
use gtk::glib::{self, clone, Priority, Propagation};
use gtk::prelude::*;
use gtk::{
    Application, Builder, FileChooserAction, FileChooserButton, FileChooserDialog, FileFilter,
    Label, ListBox, ResponseType, SpinButton, ToolButton, Window,
};

use std::cell::RefCell;
use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::thread;

// A struct to hold the state of a single conversion task.
// We hold a reference to the status label to update it from anywhere.
struct Task {
    iso_path: PathBuf,
    status_label: Label,
}

// A struct to hold the application's settings.
#[derive(Clone, Default)]
struct Settings {
    workers: u32,
    output_path: Option<PathBuf>,
}

fn main() {
    let app = Application::builder()
        .application_id("com.example.iso2god-rs-gui")
        .build();

    app.connect_activate(build_ui);
    app.run();
}

fn build_ui(app: &Application) {
    // Load the UI from the Glade file
    let glade_src = include_str!("../gui.glade");
    let builder = Builder::from_string(glade_src);

    // Get references to the widgets we need to interact with
    let window: Window = builder.object("main_window").expect("Could not get main_window");
    window.set_application(Some(app));

    let settings_window: Window = builder.object("settings-window").expect("Could not get settings_window");
    let task_listbox: ListBox = builder.object("task_listbox").expect("Could not get task_listbox");
    let add_iso_button: ToolButton = builder.object("add_new_iso").expect("Could not get add_new_iso");
    let convert_button: ToolButton = builder.object("convert").expect("Could not get convert");
    let settings_button: ToolButton = builder.object("settings-button").expect("Could not get settings-button");
    let workers_spin: SpinButton = builder.object("workers").expect("Could not get workers");
    let output_folder_button: FileChooserButton = builder.object("filechooserbutton1").expect("Could not get filechooserbutton1");

    // Create shared state for the application
    let tasks = Rc::new(RefCell::new(Vec::<Task>::new()));
    let settings = Rc::new(RefCell::new(Settings::default()));

    // --- Connect Settings Window signals ---
    settings_button.connect_clicked(clone!(@weak settings_window => move |_| {
        settings_window.show_all();
    }));

    // Use the GTK4 compatibility version of delete-event, which expects Propagation.
    settings_window.connect_delete_event(|win, _| {
        win.hide();
        true.into()
    });
    
    workers_spin.connect_value_changed(clone!(@strong settings => move |spin| {
        settings.borrow_mut().workers = spin.value() as u32;
    }));

    output_folder_button.connect_file_set(clone!(@strong settings => move |btn| {
        settings.borrow_mut().output_path = btn.filename();
    }));
    
    // Initialize settings from the UI
    settings.borrow_mut().workers = workers_spin.value() as u32;
    settings.borrow_mut().output_path = output_folder_button.filename();


    // --- Connect Main Window signals ---
    add_iso_button.connect_clicked(clone!(@weak window, @weak task_listbox, @strong tasks => move |_| {
        let file_chooser = FileChooserDialog::with_buttons(
            Some("Select ISO Files"),
            Some(&window),
            FileChooserAction::Open,
            &[("Open", ResponseType::Ok), ("Cancel", ResponseType::Cancel)],
        );
        file_chooser.set_select_multiple(true);
        let iso_filter = FileFilter::new();
        iso_filter.set_name(Some("ISO Images"));
        iso_filter.add_pattern("*.iso");
        iso_filter.add_pattern("*.ISO");
        file_chooser.add_filter(iso_filter);

        file_chooser.connect_response(clone!(@weak task_listbox, @strong tasks => move |dialog, response| {
            if response == ResponseType::Ok {
                for path in dialog.filenames() {
                    let status_label = add_task_row(&task_listbox, &path);
                    tasks.borrow_mut().push(Task { iso_path: path, status_label });
                }
            }
            dialog.close();
        }));
        file_chooser.show_all();
    }));

    convert_button.connect_clicked(clone!(@strong tasks, @strong settings => move |_| {
        let settings = settings.borrow().clone();
        if settings.output_path.is_none() {
            eprintln!("Output path is not set!");
            // Optionally, show a dialog to the user
            return;
        }

        // Drain the tasks from the shared vector to process them
        let tasks_to_run: Vec<_> = tasks.borrow_mut().drain(..).collect();

        for Task { iso_path, status_label } in tasks_to_run {
            let settings = settings.clone();
            let (tx, rx) = glib::MainContext::channel::<String>(Priority::DEFAULT);

            // Update label in the UI thread when a message is received
            rx.attach(None, clone!(@weak status_label => @default-return glib::ControlFlow::Break, move |msg| {
                status_label.set_text(&msg);
                glib::ControlFlow::Continue
            }));

            // Spawn a new thread for each conversion to avoid blocking the UI
            thread::spawn(move || {
                let _ = tx.send("Converting...".to_string());
                let output_path = settings.output_path.as_ref().unwrap();

                let mut cmd = Command::new("iso2god-rs");
                cmd.arg("-j")
                   .arg(settings.workers.to_string())
                   .arg(&iso_path)
                   .arg(output_path)
                   .stdout(Stdio::piped())
                   .stderr(Stdio::piped());

                let mut child = match cmd.spawn() {
                    Ok(child) => child,
                    Err(e) => {
                        let _ = tx.send(format!("Error: {}", e));
                        return;
                    }
                };
                
                // Capture stdout and send it line-by-line to the UI thread
                if let Some(stdout) = child.stdout.take() {
                    let reader = BufReader::new(stdout);
                    for line in reader.lines().filter_map(|l| l.ok()) {
                         let _ = tx.send(line);
                    }
                }

                let status = child.wait().expect("Failed to wait for command");
                if status.success() {
                    let _ = tx.send("Done".to_string());
                } else {
                    let _ = tx.send("Error: Conversion failed".to_string());
                }
            });
        }
    }));

    window.show_all();
}

// Helper function to create a new row in our ListBox
fn add_task_row(listbox: &ListBox, path: &PathBuf) -> Label {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    row.set_margin_start(10);
    row.set_margin_end(10);
    row.set_margin_top(5);
    row.set_margin_bottom(5);

    let path_label = Label::new(path.file_name().and_then(|s| s.to_str()));
    path_label.set_xalign(0.0); // Align left

    let status_label = Label::new(Some("Pending"));
    status_label.set_xalign(1.0); // Align right

    row.pack_start(&path_label, true, true, 0);
    row.pack_start(&status_label, false, true, 0);

    listbox.add(&row);
    listbox.show_all();

    status_label
}